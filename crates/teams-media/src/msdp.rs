//! The MP's MS-SDP answer (docs/calling.md §7), read into what str0m's Direct API needs:
//! ICE credentials, the DTLS fingerprint and role, standard candidates, and per m-line the
//! MP's own payload types (matched by codec name, not by our offer's PTs) and SSRC ranges.

/// One m-line of the answer.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MediaLine {
    pub mid: String,
    /// `audio`, `video` or `x-data`.
    pub kind: String,
    /// `sendrecv` when the line has no direction attribute.
    pub direction: String,
    pub label: String,
    /// `a=x-source-streamid`: the roster's `sourceId` for this line.
    pub stream_id: Option<u32>,
    /// `a=x-ssrc-range`: the SSRCs the MP sends on this line.
    pub ssrc_range: Option<(u32, u32)>,
    /// `a=ssrc-group:FID <main> <rtx>`: the SSRC the MP sends this line's video on, and its RTX.
    pub fid: Option<(u32, u32)>,
    /// `(pt, codec name, clock rate)` from `a=rtpmap`, in m-line order.
    pub codecs: Vec<(u8, String, u32)>,
}

impl MediaLine {
    /// The MP's payload type for a codec name (case-insensitive, like `OPUS` vs `opus`).
    pub fn pt(&self, codec: &str) -> Option<u8> {
        self.codecs.iter().find(|(_, name, _)| name.eq_ignore_ascii_case(codec)).map(|(pt, _, _)| *pt)
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    pub ufrag: String,
    pub pwd: String,
    /// `sha-256 AA:BB:…`, the form str0m's `Fingerprint` parses.
    pub fingerprint: String,
    /// `passive` from the MP: we are the DTLS client.
    pub setup: String,
    pub ice_lite: bool,
    /// Standard `candidate:…` strings (see [`standard_candidate`]).
    pub candidates: Vec<String>,
    pub media: Vec<MediaLine>,
}

impl Answer {
    pub fn line(&self, mid: &str) -> Option<&MediaLine> {
        self.media.iter().find(|m| m.mid == mid)
    }
}

/// Parses the answer. ICE and DTLS attributes are the same on every line (bundle), so the
/// first one seen wins.
pub fn parse_answer(sdp: &str) -> Result<Answer, String> {
    let mut a = Answer::default();
    for line in sdp.lines().map(str::trim_end) {
        if let Some(m) = line.strip_prefix("m=") {
            let kind = m.split(' ').next().unwrap_or("").to_string();
            a.media.push(MediaLine { kind, direction: "sendrecv".into(), ..Default::default() });
            continue;
        }
        let Some(attr) = line.strip_prefix("a=") else { continue };
        let (name, value) = attr.split_once(':').unwrap_or((attr, ""));
        let first = |s: &mut String| {
            if s.is_empty() {
                *s = value.trim().to_string();
            }
        };
        match name {
            "ice-ufrag" => first(&mut a.ufrag),
            "ice-pwd" => first(&mut a.pwd),
            "fingerprint" => first(&mut a.fingerprint),
            "setup" => first(&mut a.setup),
            "ice-lite" => a.ice_lite = true,
            "candidate" => a.candidates.extend(standard_candidate(value)),
            _ => {}
        }
        let Some(m) = a.media.last_mut() else { continue };
        match name {
            "mid" => m.mid = value.to_string(),
            "label" => m.label = value.to_string(),
            "sendrecv" | "sendonly" | "recvonly" | "inactive" => m.direction = name.to_string(),
            "x-source-streamid" => m.stream_id = value.trim().parse().ok(),
            "x-ssrc-range" => {
                m.ssrc_range = value.split_once('-').and_then(|(f, l)| Some((f.trim().parse().ok()?, l.trim().parse().ok()?)))
            }
            "ssrc-group" => {
                let mut ids = value.strip_prefix("FID ").unwrap_or("").split_whitespace().filter_map(|x| x.parse().ok());
                if let (Some(main), Some(rtx)) = (ids.next(), ids.next()) {
                    m.fid = Some((main, rtx));
                }
            }
            "rtpmap" => {
                // `111 OPUS/48000/2`
                let parsed = value.split_once(' ').and_then(|(pt, enc)| {
                    let mut parts = enc.split('/');
                    Some((pt.parse().ok()?, parts.next()?.to_string(), parts.next()?.parse().ok()?))
                });
                m.codecs.extend(parsed);
            }
            _ => {}
        }
    }
    if a.ufrag.is_empty() || a.pwd.is_empty() {
        return Err("answer: no ICE credentials".into());
    }
    if a.fingerprint.is_empty() {
        return Err("answer: no DTLS fingerprint".into());
    }
    Ok(a)
}

/// An MS candidate (the value after `a=candidate:`) as a standard one str0m parses.
/// `tcp-pass` becomes `tcp … tcptype passive`; the trailing `MTURNID <id>` is dropped.
///
/// `1 1 UDP 54001663 192.0.2.1 3480 typ relay raddr 10.0.0.1 rport 3480 MTURNID 7`
/// → `candidate:1 1 udp 54001663 192.0.2.1 3480 typ relay raddr 10.0.0.1 rport 3480`
pub fn standard_candidate(ms: &str) -> Option<String> {
    let mut fields: Vec<&str> = ms.split_whitespace().collect();
    if fields.len() < 8 || fields[6] != "typ" {
        return None;
    }
    if let Some(i) = fields.iter().position(|f| f.eq_ignore_ascii_case("MTURNID")) {
        fields.truncate(i);
    }
    let proto = fields[2].to_ascii_lowercase();
    let tcp_passive = proto == "tcp-pass";
    fields[2] = if tcp_passive { "tcp" } else if proto == "udp" { "udp" } else { return None };
    let mut s = format!("candidate:{}", fields.join(" "));
    if tcp_passive {
        s += " tcptype passive";
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The MP's answer from capture d, trimmed to mid 0, one video slot, sharing and data.
    /// Addresses and ids are redacted.
    const ANSWER: &str = "v=0\r\n\
o=- 0 0 IN IP4 127.0.0.1\r\n\
s=session\r\n\
c=IN IP4 192.0.2.10\r\n\
b=CT:10000000\r\n\
t=0 0\r\n\
a=group:BUNDLE 0 1 11 12\r\n\
a=x-plaza-msi-range:1-100 101-200\r\n\
m=audio 3480 RTP/SAVP 109 120 111 97 9 0 8 13 101\r\n\
c=IN IP4 192.0.2.10\r\n\
a=rtcp:3480\r\n\
a=ice-ufrag:Ab1C\r\n\
a=ice-pwd:0123456789abcdefghijklmn\r\n\
a=fingerprint:sha-256 0A:1B:2C:3D:4E:5F:60:71:82:93:A4:B5:C6:D7:E8:F9:0A:1B:2C:3D:4E:5F:60:71:82:93:A4:B5:C6:D7:E8:F9\r\n\
a=setup:passive\r\n\
a=mid:0\r\n\
a=candidate:1 1 UDP 54001663 192.0.2.10 3480 typ relay raddr 10.0.0.5 rport 3480 MTURNID 1234567\r\n\
a=candidate:3 1 tcp-pass 18087935 192.0.2.10 3478 typ relay raddr 10.0.0.5 rport 3478\r\n\
a=candidate:4 1 UDP 54001663 2001:db8::10 3480 typ relay raddr fd00::5 rport 3480 MTURNID 1234567\r\n\
a=candidate:5 1 tcp-pass 18087935 2001:db8::10 3478 typ relay raddr fd00::5 rport 3478\r\n\
a=label:main-audio\r\n\
a=x-source-streamid:201\r\n\
a=x-ssrc-range:1000-1000\r\n\
a=rtpmap:109 SATINFB/48000/2\r\n\
a=rtpmap:120 CN/48000\r\n\
a=rtpmap:111 OPUS/48000/2\r\n\
a=rtpmap:97 RED/8000\r\n\
a=rtpmap:9 G722/8000\r\n\
a=rtpmap:0 PCMU/8000\r\n\
a=rtpmap:8 PCMA/8000\r\n\
a=rtpmap:13 CN/8000\r\n\
a=rtpmap:101 telephone-event/8000\r\n\
a=fmtp:101 0-16\r\n\
a=ptime:20\r\n\
a=rtcp-mux\r\n\
m=video 3480 RTP/SAVP 107 99\r\n\
a=ice-ufrag:Ab1C\r\n\
a=ice-pwd:0123456789abcdefghijklmn\r\n\
a=setup:passive\r\n\
a=mid:1\r\n\
a=label:main-video\r\n\
a=x-source-streamid:202\r\n\
a=x-ssrc-range:1001-1100\r\n\
a=ssrc-group:FID 1001 1051\r\n\
a=rtpmap:107 H264/90000\r\n\
a=rtpmap:99 rtx/90000\r\n\
a=fmtp:107 profile-level-id=42C01E;packetization-mode=1;max-mbps=108000;max-fs=3600;max-br=2000;max-fps=3000\r\n\
a=fmtp:99 apt=107;rtx-time=3000\r\n\
m=video 3480 RTP/SAVP 107 116 99 112\r\n\
a=mid:11\r\n\
a=label:applicationsharing-video\r\n\
a=x-source-streamid:212\r\n\
a=rtpmap:107 H264/90000\r\n\
a=rtpmap:116 AV1/90000\r\n\
a=rtpmap:99 rtx/90000\r\n\
a=rtpmap:112 rtx/90000\r\n\
a=sendonly\r\n\
m=x-data 3480 RTP/SAVP 127 126\r\n\
a=mid:12\r\n\
a=label:data\r\n\
a=x-source-streamid:213\r\n\
a=x-data-protocol:sctp\r\n\
a=rtpmap:127 x-data/90000\r\n\
a=rtpmap:126 rtx/90000\r\n";

    #[test]
    fn reads_the_mp_answer() {
        let a = parse_answer(ANSWER).unwrap();
        assert_eq!((a.ufrag.as_str(), a.pwd.as_str()), ("Ab1C", "0123456789abcdefghijklmn"));
        assert!(a.fingerprint.starts_with("sha-256 0A:1B:"));
        assert_eq!(a.setup, "passive");
        assert!(!a.ice_lite);
        assert_eq!(a.media.len(), 4);
        assert_eq!(a.candidates.len(), 4);

        let audio = a.line("0").unwrap();
        assert_eq!((audio.kind.as_str(), audio.label.as_str(), audio.direction.as_str()), ("audio", "main-audio", "sendrecv"));
        assert_eq!(audio.stream_id, Some(201));
        assert_eq!(audio.ssrc_range, Some((1000, 1000)));
        assert_eq!(audio.codecs.len(), 9);
        // Matched by name: the MP writes `OPUS`, and its CN/48000 and telephone-event are its own PTs.
        assert_eq!(audio.pt("opus"), Some(111));
        assert_eq!(audio.pt("CN"), Some(120));
        assert_eq!(audio.pt("telephone-event"), Some(101));
        assert_eq!(audio.pt("SATINFB"), Some(109));

        let video = a.line("1").unwrap();
        assert_eq!(video.pt("H264"), Some(107));
        assert_eq!(video.pt("rtx"), Some(99));
        assert_eq!(video.ssrc_range, Some((1001, 1100)));
        assert_eq!(video.fid, Some((1001, 1051)));
        assert_eq!(audio.fid, None);
        let share = a.line("11").unwrap();
        assert_eq!((share.direction.as_str(), share.pt("AV1")), ("sendonly", Some(116)));
        let data = a.line("12").unwrap();
        assert_eq!((data.kind.as_str(), data.stream_id), ("x-data", Some(213)));
        assert!(a.line("5").is_none());
    }

    #[test]
    fn rejects_an_answer_without_ice_or_dtls() {
        assert!(parse_answer("v=0\r\nm=audio 1 RTP/SAVP 0\r\n").is_err());
        assert!(parse_answer("v=0\r\na=ice-ufrag:a\r\na=ice-pwd:b\r\n").is_err());
    }

    #[test]
    fn candidates_become_standard() {
        assert_eq!(
            standard_candidate("1 1 UDP 54001663 192.0.2.10 3480 typ relay raddr 10.0.0.5 rport 3480 MTURNID 1234567").as_deref(),
            Some("candidate:1 1 udp 54001663 192.0.2.10 3480 typ relay raddr 10.0.0.5 rport 3480")
        );
        assert_eq!(
            standard_candidate("3 1 tcp-pass 18087935 192.0.2.10 3478 typ relay raddr 10.0.0.5 rport 3478").as_deref(),
            Some("candidate:3 1 tcp 18087935 192.0.2.10 3478 typ relay raddr 10.0.0.5 rport 3478 tcptype passive")
        );
        assert_eq!(standard_candidate("1 1 udp 2122194687 192.168.1.14 60469 typ host").as_deref(), Some("candidate:1 1 udp 2122194687 192.168.1.14 60469 typ host"));
        assert_eq!(standard_candidate("1 1 sctp 1 192.0.2.10 1 typ host"), None);
        assert_eq!(standard_candidate("garbage"), None);
        // str0m accepts what we produce.
        for c in parse_answer(ANSWER).unwrap().candidates {
            str0m::Candidate::from_sdp_string(&c).unwrap_or_else(|e| panic!("{c}: {e}"));
        }
    }
}

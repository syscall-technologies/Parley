//! H.264 over RTP (RFC 6184, packetization-mode 1), for screen sharing. VideoToolbox hands
//! us AVCC access units (4-byte big-endian NAL lengths); they go out as single-NAL packets,
//! or as FU-A fragments when a NAL is larger than the payload budget. str0m keeps its own
//! packetizers private, and we run it in RTP mode (docs/calling.md §15).

const FU_A: u8 = 28;

/// The NAL units of an AVCC access unit (4-byte length prefixes). A truncated tail is dropped.
pub fn avcc_nalus(mut data: &[u8]) -> Vec<&[u8]> {
    let mut nalus = Vec::new();
    while data.len() >= 4 {
        let len = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
        let Some(nalu) = data.get(4..4 + len) else { break };
        if !nalu.is_empty() {
            nalus.push(nalu);
        }
        data = &data[4 + len..];
    }
    nalus
}

/// RTP payloads for one access unit, in order. The last one carries the marker bit.
pub fn packetize(nalus: &[&[u8]], mtu: usize) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for nalu in nalus.iter().filter(|n| !n.is_empty()) {
        if nalu.len() <= mtu {
            out.push(nalu.to_vec());
            continue;
        }
        // FU-A: indicator (F, NRI, type 28), header (S, E, original type), then the
        // NAL body without its own header byte.
        let indicator = (nalu[0] & 0xE0) | FU_A;
        let body = &nalu[1..];
        let chunks = body.chunks(mtu - 2);
        let n = chunks.len();
        for (i, chunk) in chunks.enumerate() {
            let mut header = nalu[0] & 0x1F;
            if i == 0 {
                header |= 0x80;
            }
            if i == n - 1 {
                header |= 0x40;
            }
            let mut p = Vec::with_capacity(chunk.len() + 2);
            p.extend_from_slice(&[indicator, header]);
            p.extend_from_slice(chunk);
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_avcc() {
        let au = [0, 0, 0, 2, 0x67, 0x42, 0, 0, 0, 1, 0x68, 0, 0, 0, 3, 0x65, 1, 2];
        assert_eq!(avcc_nalus(&au), vec![&[0x67, 0x42][..], &[0x68][..], &[0x65, 1, 2][..]]);
        // A length running past the end is dropped.
        assert_eq!(avcc_nalus(&[0, 0, 0, 9, 0x65, 1]), Vec::<&[u8]>::new());
        assert!(avcc_nalus(&[]).is_empty());
    }

    #[test]
    fn small_nalus_go_alone() {
        let sps = [0x67, 0x42, 0xC0, 0x1F];
        let pps = [0x68, 0xCE];
        let idr = [0x65, 1, 2, 3];
        let p = packetize(&[&sps, &pps, &idr], 100);
        assert_eq!(p, vec![sps.to_vec(), pps.to_vec(), idr.to_vec()]);
    }

    #[test]
    fn large_nalus_are_fu_a() {
        // NRI 3, type 5 (IDR), 10 body bytes, budget 6 → 4 body bytes per fragment.
        let nalu: Vec<u8> = std::iter::once(0x65).chain(1..=10).collect();
        let p = packetize(&[&nalu], 6);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], vec![0x7C, 0x85, 1, 2, 3, 4]);
        assert_eq!(p[1], vec![0x7C, 0x05, 5, 6, 7, 8]);
        assert_eq!(p[2], vec![0x7C, 0x45, 9, 10]);
        assert!(p.iter().all(|x| x.len() <= 6));
        // Reassembly gives the NAL back.
        let mut back = vec![(p[0][0] & 0xE0) | (p[0][1] & 0x1F)];
        p.iter().for_each(|x| back.extend_from_slice(&x[2..]));
        assert_eq!(back, nalu);
    }
}

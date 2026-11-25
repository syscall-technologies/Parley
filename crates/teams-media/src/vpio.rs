//! Echo cancellation on macOS: Apple's Voice Processing IO unit, which opens the mic (input
//! element 1) and the speaker (output element 0) together and cancels what it plays from
//! what it hears. It always adds its own noise suppression and AGC (AGC can be switched,
//! noise suppression only together with everything else). We ask for 48 kHz mono float on
//! both sides; the unit converts from the devices' formats.

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::Arc;

use objc2_audio_toolbox::{
    AudioComponentDescription, AudioComponentFindNext, AudioComponentInstanceDispose, AudioComponentInstanceNew, AudioOutputUnitStart,
    AudioOutputUnitStop, AudioUnit, AudioUnitElement, AudioUnitGetProperty, AudioUnitInitialize, AudioUnitPropertyID, AudioUnitRender,
    AudioUnitRenderActionFlags, AudioUnitScope, AudioUnitSetProperty, AudioUnitUninitialize, AURenderCallbackStruct,
    AUVoiceIOOtherAudioDuckingConfiguration, AUVoiceIOOtherAudioDuckingLevel, kAUVoiceIOProperty_OtherAudioDuckingConfiguration,
    kAUVoiceIOProperty_VoiceProcessingEnableAGC, kAudioOutputUnitProperty_CurrentDevice, kAudioOutputUnitProperty_EnableIO,
    kAudioOutputUnitProperty_SetInputCallback, kAudioUnitManufacturer_Apple, kAudioUnitProperty_SetRenderCallback,
    kAudioUnitProperty_StreamFormat, kAudioUnitScope_Global, kAudioUnitScope_Input, kAudioUnitScope_Output,
    kAudioUnitSubType_VoiceProcessingIO, kAudioUnitType_Output,
};
use objc2_core_audio::{
    kAudioHardwarePropertyTranslateUIDToDevice, kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectUnknown,
    AudioObjectGetPropertyData, AudioObjectID, AudioObjectPropertyAddress,
};
use objc2_core_audio_types::{kAudioFormatFlagsNativeFloatPacked, kAudioFormatLinearPCM, AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp};
use objc2_core_foundation::CFString;

use crate::audio::{push_mic, PlaybackState, Queue, Speaker};

const RATE: u32 = 48_000;
const INPUT: AudioUnitElement = 1;
const OUTPUT: AudioUnitElement = 0;
/// The most frames one callback asks for (the unit's default `MaximumFramesPerSlice`).
const MAX_FRAMES: usize = 4096;

/// A running Voice Processing IO unit; dropping it stops and disposes of it.
pub struct Unit {
    unit: AudioUnit,
    /// The client side rate (what the queues hold).
    pub rate: u32,
    // The callbacks' state, alive as long as the unit.
    _input: Box<InputCtx>,
    _output: Box<Option<Speaker>>,
}

// The unit is only touched by its owner thread and its own IO thread.
unsafe impl Send for Unit {}

struct InputCtx {
    unit: AudioUnit,
    queue: Queue,
    buf: Vec<f32>,
}

type Opened = (Unit, Queue, Option<(Queue, Arc<PlaybackState>)>);

impl Unit {
    /// Opens the mic (`None` = the system default) and the speaker (`None` = nothing
    /// played, `Some(None)` = the system default); a saved device that is gone is the default.
    pub fn open(mic: Option<&str>, speaker: Option<Option<&str>>) -> Result<Opened, String> {
        let desc = AudioComponentDescription {
            componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_VoiceProcessingIO,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        let component = unsafe { AudioComponentFindNext(std::ptr::null_mut(), NonNull::from(&desc)) };
        if component.is_null() {
            return Err("no Voice Processing IO unit".into());
        }
        let mut unit: AudioUnit = std::ptr::null_mut();
        check(unsafe { AudioComponentInstanceNew(component, NonNull::from(&mut unit)) }, "create")?;
        let (queue, speaker_ctx) = (Queue::default(), speaker.map(|_| Speaker::new(RATE)));
        let mut this = Unit {
            unit,
            rate: RATE,
            _input: Box::new(InputCtx { unit, queue: queue.clone(), buf: vec![0.0; MAX_FRAMES] }),
            _output: Box::new(None),
        };
        let playback = speaker_ctx.map(|(sp, q, st)| {
            *this._output = Some(sp);
            (q, st)
        });
        this.setup(mic, speaker.flatten())?;
        check(unsafe { AudioUnitInitialize(unit) }, "initialize")?;
        check(unsafe { AudioOutputUnitStart(unit) }, "start")?;
        log::info!("vpio: started (agc {:?}, mic mode {})", this.get_u32(kAUVoiceIOProperty_VoiceProcessingEnableAGC, kAudioUnitScope_Global, INPUT), mic_mode());
        Ok((this, queue, playback))
    }

    fn setup(&mut self, mic: Option<&str>, speaker: Option<&str>) -> Result<(), String> {
        self.set(kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Input, INPUT, &1u32, "enable mic")?;
        self.set(kAudioOutputUnitProperty_EnableIO, kAudioUnitScope_Output, OUTPUT, &1u32, "enable speaker")?;
        // The picked devices; otherwise the unit follows the system defaults.
        if let Some(id) = mic.and_then(device_id) {
            self.set(kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, INPUT, &id, "mic device")?;
        }
        if let Some(id) = speaker.and_then(device_id) {
            self.set(kAudioOutputUnitProperty_CurrentDevice, kAudioUnitScope_Global, OUTPUT, &id, "speaker device")?;
        }
        let format = AudioStreamBasicDescription {
            mSampleRate: RATE as f64,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
            mBytesPerPacket: 4,
            mFramesPerPacket: 1,
            mBytesPerFrame: 4,
            mChannelsPerFrame: 1,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        self.set(kAudioUnitProperty_StreamFormat, kAudioUnitScope_Output, INPUT, &format, "mic format")?;
        self.set(kAudioUnitProperty_StreamFormat, kAudioUnitScope_Input, OUTPUT, &format, "speaker format")?;
        let input = AURenderCallbackStruct { inputProc: Some(on_input), inputProcRefCon: &mut *self._input as *mut InputCtx as *mut c_void };
        self.set(kAudioOutputUnitProperty_SetInputCallback, kAudioUnitScope_Global, INPUT, &input, "mic callback")?;
        let output = AURenderCallbackStruct { inputProc: Some(on_output), inputProcRefCon: &mut *self._output as *mut Option<Speaker> as *mut c_void };
        self.set(kAudioUnitProperty_SetRenderCallback, kAudioUnitScope_Input, OUTPUT, &output, "speaker callback")?;
        // Other apps' audio (music) on our speaker as loud as the unit allows while we run
        // (macOS 14+). Measured: the default ducks it by about 60 dB, `Min` by about 16 dB;
        // it cannot be turned off.
        let ducking = AUVoiceIOOtherAudioDuckingConfiguration { mEnableAdvancedDucking: 0, mDuckingLevel: AUVoiceIOOtherAudioDuckingLevel::Min };
        if let Err(e) = self.set(kAUVoiceIOProperty_OtherAudioDuckingConfiguration, kAudioUnitScope_Global, OUTPUT, &ducking, "ducking") {
            log::warn!("vpio: {e}");
        }
        Ok(())
    }

    fn set<T>(&self, id: AudioUnitPropertyID, scope: AudioUnitScope, element: AudioUnitElement, value: &T, what: &str) -> Result<(), String> {
        let size = std::mem::size_of::<T>() as u32;
        check(unsafe { AudioUnitSetProperty(self.unit, id, scope, element, value as *const T as *const c_void, size) }, what)
    }

    fn get_u32(&self, id: AudioUnitPropertyID, scope: AudioUnitScope, element: AudioUnitElement) -> Option<u32> {
        let (mut value, mut size) = (0u32, 4u32);
        let status = unsafe { AudioUnitGetProperty(self.unit, id, scope, element, NonNull::from(&mut value).cast(), NonNull::from(&mut size)) };
        (status == 0).then_some(value)
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        unsafe {
            AudioOutputUnitStop(self.unit);
            AudioUnitUninitialize(self.unit);
            AudioComponentInstanceDispose(self.unit);
        }
    }
}

fn check(status: i32, what: &str) -> Result<(), String> {
    if status == 0 { Ok(()) } else { Err(format!("{what}: OSStatus {status}")) }
}

/// A cpal device id (`coreaudio:<UID>`) → its CoreAudio device; `None` if it is gone.
fn device_id(cpal_id: &str) -> Option<AudioObjectID> {
    let uid = CFString::from_str(cpal_id.strip_prefix("coreaudio:")?);
    let uid_ref: *const CFString = &*uid;
    let address = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyTranslateUIDToDevice,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let (mut id, mut size): (AudioObjectID, u32) = (kAudioObjectUnknown, 4);
    let qualifier = &uid_ref as *const *const CFString as *const c_void;
    let status = unsafe {
        AudioObjectGetPropertyData(1, NonNull::from(&address), size_of::<*const CFString>() as u32, qualifier, NonNull::from(&mut size), NonNull::from(&mut id).cast())
    };
    (status == 0 && id != kAudioObjectUnknown).then_some(id)
}

/// The macOS mic mode (Control Center: Standard, Voice Isolation, Wide Spectrum), which
/// applies on top of Voice Processing IO and which only the user can change.
fn mic_mode() -> &'static str {
    use objc2_av_foundation::{AVCaptureDevice, AVCaptureMicrophoneMode};
    match unsafe { AVCaptureDevice::activeMicrophoneMode() } {
        AVCaptureMicrophoneMode::Standard => "standard",
        AVCaptureMicrophoneMode::WideSpectrum => "wide spectrum",
        AVCaptureMicrophoneMode::VoiceIsolation => "voice isolation",
        _ => "unknown",
    }
}

/// The mic: pulls the processed (echo-cancelled) samples from element 1.
unsafe extern "C-unwind" fn on_input(
    refcon: NonNull<c_void>,
    flags: NonNull<AudioUnitRenderActionFlags>,
    time: NonNull<AudioTimeStamp>,
    _bus: u32,
    frames: u32,
    _data: *mut AudioBufferList,
) -> i32 {
    let ctx = unsafe { refcon.cast::<InputCtx>().as_mut() };
    let n = (frames as usize).min(MAX_FRAMES);
    let mut list = AudioBufferList {
        mNumberBuffers: 1,
        mBuffers: [AudioBuffer { mNumberChannels: 1, mDataByteSize: n as u32 * 4, mData: ctx.buf.as_mut_ptr().cast() }],
    };
    let status = unsafe { AudioUnitRender(ctx.unit, flags.as_ptr(), time, INPUT, n as u32, NonNull::from(&mut list)) };
    if status == 0 {
        push_mic(&ctx.queue, ctx.buf[..n].iter().copied(), RATE);
    }
    status
}

/// The speaker: what the unit plays (and cancels from the mic).
unsafe extern "C-unwind" fn on_output(
    refcon: NonNull<c_void>,
    _flags: NonNull<AudioUnitRenderActionFlags>,
    _time: NonNull<AudioTimeStamp>,
    _bus: u32,
    _frames: u32,
    data: *mut AudioBufferList,
) -> i32 {
    let speaker = unsafe { refcon.cast::<Option<Speaker>>().as_mut() };
    let Some(list) = (unsafe { data.as_mut() }) else { return 0 };
    let buffers = unsafe { std::slice::from_raw_parts_mut(list.mBuffers.as_mut_ptr(), list.mNumberBuffers as usize) };
    for b in buffers {
        if b.mData.is_null() {
            continue;
        }
        let out = unsafe { std::slice::from_raw_parts_mut(b.mData.cast::<f32>(), b.mDataByteSize as usize / 4) };
        match speaker {
            Some(sp) => sp.fill(out, b.mNumberChannels.max(1) as usize),
            None => out.fill(0.0),
        }
    }
    0
}

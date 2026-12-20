//! WASAPI process loopback. Never open a microphone or the system-wide mix.
//! The worker retains only one analysis window and stops with its owner.
use std::{
    sync::{Arc, Mutex, Weak, mpsc},
    time::Duration,
};
use windows::{
    Win32::{
        Media::Audio::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    },
    core::{HRESULT, Interface, PROPVARIANT, Result, imp, implement},
};
struct Window {
    samples: [f32; crate::visualize::FFT_SIZE],
    levels: std::collections::VecDeque<u16>,
    peak: u16,
    frames: usize,
    peaks_enabled: bool,
}
type Samples = Mutex<Window>;

impl Window {
    fn push(&mut self, frames: usize, samples: Option<&[i16]>) {
        push(&mut self.samples, frames, samples);
        if !self.peaks_enabled {
            return;
        }
        // Keep only the last second of 50 ms stereo peaks between player ticks.
        let mut offset = 0;
        while offset < frames {
            let count = (2205 - self.frames).min(frames - offset);
            if let Some(pcm) = samples {
                let part = &pcm[offset * 2..(offset + count) * 2];
                self.peak = self
                    .peak
                    .max(part.iter().map(|x| x.unsigned_abs()).max().unwrap_or(0));
            }
            offset += count;
            self.frames += count;
            if self.frames == 2205 {
                if self.levels.len() == 20 {
                    self.levels.pop_front();
                }
                self.levels.push_back(std::mem::take(&mut self.peak));
                self.frames = 0;
            }
        }
    }
}
impl Default for Window {
    fn default() -> Self {
        Self {
            samples: [0.; crate::visualize::FFT_SIZE],
            levels: std::collections::VecDeque::with_capacity(20),
            peak: 0,
            frames: 0,
            peaks_enabled: true,
        }
    }
}

#[test]
fn stereo_peaks_span_packets_and_stay_bounded() {
    let mut window = Window::default();
    window.push(1, Some(&[0, i16::MIN]));
    window.push(2204, None);
    assert_eq!(window.levels.front(), Some(&32768));
    for _ in 0..20 {
        window.push(2205, None);
    }
    assert_eq!(window.levels.len(), 20);
    assert!(window.levels.iter().all(|v| *v == 0));
}

pub(super) struct Tap(Arc<Samples>, pub(super) u32);
impl Tap {
    pub(super) fn new(pid: u32) -> Self {
        let data = Arc::new(Mutex::new(Window::default()));
        let worker = Arc::downgrade(&data);
        std::thread::spawn(move || {
            // SAFETY: This thread owns COM initialization and every audio interface.
            unsafe {
                if CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() {
                    let _ = capture(worker, pid);
                    CoUninitialize();
                }
            }
        });
        Self(data, pid)
    }
    pub(super) fn read(&self, out: &mut [f32]) -> Option<u32> {
        out.copy_from_slice(&self.0.try_lock().ok()?.samples);
        Some(44100)
    }
    pub(super) fn enable_peaks(&self, enabled: bool) {
        if let Ok(mut window) = self.0.try_lock()
            && window.peaks_enabled != enabled
        {
            window.peaks_enabled = enabled;
            window.frames = 0;
            window.peak = 0;
            window.levels.clear();
        }
    }
    pub(super) fn take_levels(&self) -> Option<Vec<u16>> {
        Some(self.0.try_lock().ok()?.levels.drain(..).collect())
    }
}
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Ready(mpsc::SyncSender<()>);
impl IActivateAudioInterfaceCompletionHandler_Impl for Ready {
    fn ActivateCompleted(&self, _: Option<&IActivateAudioInterfaceAsyncOperation>) -> Result<()> {
        let _ = self.0.try_send(());
        Ok(())
    }
}
unsafe fn capture(owner: Weak<Samples>, pid: u32) -> Result<()> {
    // SAFETY: The blob borrows params during activation. Never let PropVariantClear
    // free the stack pointer. The completion callback only signals our MTA thread.
    unsafe {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };
        let mut raw: imp::PROPVARIANT = std::mem::zeroed();
        raw.Anonymous.Anonymous.vt = 65; // VT_BLOB
        raw.Anonymous.Anonymous.Anonymous.blob = imp::BLOB {
            cbSize: std::mem::size_of_val(&params) as u32,
            pBlobData: std::ptr::addr_of_mut!(params).cast(),
        };
        let blob = std::mem::ManuallyDrop::new(PROPVARIANT::from_raw(raw));
        let (tx, rx) = mpsc::sync_channel(1);
        let handler: IActivateAudioInterfaceCompletionHandler = Ready(tx).into();
        let op = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*blob),
            &handler,
        )?;
        if rx.recv_timeout(Duration::from_secs(5)).is_err() {
            return Err(windows::Win32::Foundation::E_FAIL.into());
        }
        let mut status = HRESULT::default();
        let mut interface = None;
        op.GetActivateResult(&mut status, &mut interface)?;
        status.ok()?;
        let Some(interface) = interface else {
            return Ok(());
        };
        let client: IAudioClient = interface.cast()?;
        let format = WAVEFORMATEX {
            wFormatTag: 1,
            nChannels: 2,
            nSamplesPerSec: 44100,
            nAvgBytesPerSec: 176400,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
            1_000_000,
            0,
            &format,
            None,
        )?;
        let input: IAudioCaptureClient = client.GetService()?;
        client.Start()?;
        while owner.strong_count() > 0 {
            std::thread::sleep(Duration::from_millis(12));
            while input.GetNextPacketSize()? > 0 {
                let mut ptr = std::ptr::null_mut();
                let mut frames = 0;
                let mut flags = 0;
                input.GetBuffer(&mut ptr, &mut frames, &mut flags, None, None)?;
                if let Some(shared) = owner.upgrade()
                    && let Ok(mut data) = shared.lock()
                {
                    // GetBuffer supplies two signed samples per frame until ReleaseBuffer.
                    let n = frames as usize;
                    let samples =
                        if ptr.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                            None
                        } else {
                            Some(std::slice::from_raw_parts(ptr.cast::<i16>(), n * 2))
                        };
                    data.push(n, samples);
                }
                input.ReleaseBuffer(frames)?;
            }
        }
        client.Stop()
    }
}
fn push(out: &mut [f32], frames: usize, samples: Option<&[i16]>) {
    let count = frames.min(out.len());
    out.copy_within(count.., 0);
    let start = out.len() - count;
    for (i, s) in out[start..].iter_mut().enumerate() {
        let j = (frames - count + i) * 2;
        *s = samples.map_or(0., |pcm| (pcm[j] as f32 + pcm[j + 1] as f32) / 65536.);
    }
}
#[test]
fn stereo_and_silent_packets() {
    let mut out = [0.; 3];
    push(
        &mut out,
        4,
        Some(&[1, 2, 16384, 16384, 0, 0, -16384, -16384]),
    );
    assert_eq!(out, [0.5, 0., -0.5]);
    push(&mut out, 2, None);
    assert_eq!(out, [-0.5, 0., 0.]);
}

#[test]
#[ignore = "Windows process loopback activation, test process only"]
fn activate_process_audio() {
    let owner = Arc::new(Mutex::new(Window::default()));
    let worker = Arc::downgrade(&owner);
    drop(owner);
    // With the owner dropped this only opens and closes the client.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        let result = capture(worker, std::process::id());
        CoUninitialize();
        result.unwrap();
    }
}
#[test]
#[ignore = "Hidden WebView2 test with a near-silent synthetic signal"]
fn webview_samples() {
    use raw_window_handle::{HasWindowHandle, Win32WindowHandle, WindowHandle};
    use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};
    use wry::{WebViewBuilderExtWindows, WebViewExtWindows};
    struct Hidden(HWND);
    impl HasWindowHandle for Hidden {
        fn window_handle(
            &self,
        ) -> std::result::Result<WindowHandle<'_>, raw_window_handle::HandleError> {
            let handle = Win32WindowHandle::new(std::num::NonZeroIsize::new(self.0.0).unwrap());
            Ok(unsafe { WindowHandle::borrow_raw(handle.into()) })
        }
    }
    impl Drop for Hidden {
        fn drop(&mut self) {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
    let root = Hidden(unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            windows::core::w!("STATIC"),
            None,
            WS_POPUP,
            0,
            0,
            320,
            240,
            None,
            None,
            None,
            None,
        )
    });
    let temp = tempfile::tempdir().unwrap();
    let mut context = wry::WebContext::new(Some(temp.path().to_owned()));
    let view=wry::WebViewBuilder::new_with_web_context(&mut context)
.with_focused(false).with_visible(false)
.with_additional_browser_args("--autoplay-policy=no-user-gesture-required")
.with_html(r#"<script>const ac=new AudioContext(),s=ac.createOscillator(),g=ac.createGain();s.frequency.value=18000;g.gain.value=0.00015;s.connect(g).connect(ac.destination);s.start();ac.resume();</script>"#)
.build_as_child(&root).unwrap();
    let mut pid = 0;
    // SAFETY: Called on the WebView's owning thread with writable PID storage.
    unsafe {
        view.webview().BrowserProcessId(&mut pid).unwrap();
    }
    assert_ne!(pid, 0);
    let tap = Tap::new(pid);
    let mut out = [0.; crate::visualize::FFT_SIZE];
    let mut peak = 0f32;
    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(8) {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
        if tap.read(&mut out).is_some() {
            peak = out.iter().map(|x| x.abs()).fold(peak, f32::max);
        }
        if peak > 0.00007 {
            break;
        }
    }
    eprintln!("WebView2 process loopback peak {peak}");
    assert!(peak > 0.00007);
}

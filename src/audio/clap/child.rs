//! The plugin host process. The player starts itself again with
//! `--clap-host` and talks to it over stdin and stdout (see `wire`). The
//! main thread owns the plugin and its editor window; the reader thread
//! runs the audio, as CLAP keeps those two apart.

use super::{Descriptor, MAX_FRAMES, wire};
use clack_extensions::audio_ports::{
    AudioPortFlags, AudioPortInfoBuffer, AudioPortRescanFlags, HostAudioPorts, HostAudioPortsImpl,
    PluginAudioPorts,
};
#[cfg(windows)]
use clack_extensions::gui::Window as ClapWindow;
use clack_extensions::gui::{
    GuiApiType, GuiConfiguration, GuiSize, HostGui, HostGuiImpl, PluginGui,
};
use clack_extensions::latency::{HostLatency, HostLatencyImpl, PluginLatency};
use clack_extensions::log::{HostLog, HostLogImpl, LogSeverity};
use clack_extensions::params::{
    HostParams, HostParamsImplMainThread, HostParamsImplShared, ParamClearFlags, ParamRescanFlags,
    PluginParams,
};
use clack_extensions::state::{HostState, HostStateImpl, PluginState};
use clack_host::prelude::*;
use std::cell::Cell;
#[cfg(windows)]
use std::ffi::c_void;
use std::ffi::{CString, OsString};
use std::io::{self, Write};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GWL_EXSTYLE, GWL_STYLE, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, MSG,
    MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassW, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DPICHANGED, WM_SIZE, WNDCLASSW,
    WS_CAPTION, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_OVERLAPPEDWINDOW, WS_SYSMENU,
};
#[cfg(windows)]
use windows::core::{HSTRING, w};

/// Runs the host process when the player was started as one, and returns
/// its exit code. Returns `None` for a normal start.
pub fn child_main() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next()?;
    match mode.to_str()? {
        "--clap-host" => Some(host()),
        "--clap-scan" => Some(scan(args.next()?)),
        _ => None,
    }
}

fn scan(path: OsString) -> i32 {
    let result = list(&path);
    let mut out = io::stdout().lock();
    let _ = serde_json::to_writer(&mut out, &result);
    let _ = out.flush();
    0
}

fn list(path: &OsString) -> Result<Vec<Descriptor>, String> {
    // SAFETY: loading a plugin runs its code. That is the point of this
    // process: whatever it does stays here.
    let entry = unsafe { PluginEntry::load(path) }
        .map_err(|error| format!("The file is not a CLAP plugin: {error}"))?;
    let factory = entry
        .get_plugin_factory()
        .ok_or("The file holds no CLAP plugins.")?;
    Ok(factory
        .plugin_descriptors()
        .filter_map(|descriptor| {
            let id = descriptor.id()?.to_str().ok()?.to_owned();
            let text = |value: Option<&std::ffi::CStr>| {
                value
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default()
                    .to_owned()
            };
            let name = Some(text(descriptor.name()))
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| id.clone());
            Some(Descriptor {
                vendor: text(descriptor.vendor()),
                effect: descriptor
                    .features()
                    .any(|feature| feature.to_bytes() == b"audio-effect"),
                id,
                name,
            })
        })
        .collect())
}

#[derive(Default)]
struct Shared {
    callback: AtomicBool,
    flush: AtomicBool,
    closed: AtomicBool,
    resize: Mutex<Option<GuiSize>>,
}

impl SharedHandler<'_> for Shared {
    fn request_restart(&self) {}
    fn request_process(&self) {}
    fn request_callback(&self) {
        self.callback.store(true, Relaxed);
    }
}

impl HostLogImpl for Shared {
    fn log(&self, _: LogSeverity, _: &str) {}
}

impl HostGuiImpl for Shared {
    fn resize_hints_changed(&self) {}

    fn request_resize(&self, size: GuiSize) -> Result<(), HostError> {
        *self.resize.lock().unwrap_or_else(|e| e.into_inner()) = Some(size);
        Ok(())
    }

    fn request_show(&self) -> Result<(), HostError> {
        Ok(())
    }

    fn request_hide(&self) -> Result<(), HostError> {
        Ok(())
    }

    fn closed(&self, _: bool) {
        self.closed.store(true, Relaxed);
    }
}

impl HostParamsImplShared for Shared {
    fn request_flush(&self) {
        self.flush.store(true, Relaxed);
    }
}

struct MainThread<'a> {
    dirty: Cell<bool>,
    _shared: &'a Shared,
}

impl<'a> MainThreadHandler<'a> for MainThread<'a> {}

impl HostParamsImplMainThread for MainThread<'_> {
    fn rescan(&self, _: ParamRescanFlags) {}
    fn clear(&self, _: ClapId, _: ParamClearFlags) {}
}

impl HostStateImpl for MainThread<'_> {
    fn mark_dirty(&self) {
        self.dirty.set(true);
    }
}

impl HostLatencyImpl for MainThread<'_> {
    fn changed(&self) {}
}

impl HostAudioPortsImpl for MainThread<'_> {
    fn is_rescan_flag_supported(&self, _: AudioPortRescanFlags) -> bool {
        false
    }
    fn rescan(&self, _: AudioPortRescanFlags) {}
}

struct Clap;

impl HostHandlers for Clap {
    type Shared<'a> = Shared;
    type MainThread<'a> = MainThread<'a>;
    type AudioProcessor<'a> = ();

    fn declare_extensions(builder: &mut HostExtensions<Self>, _: &Self::Shared<'_>) {
        builder
            .register::<HostLog>()
            .register::<HostGui>()
            .register::<HostParams>()
            .register::<HostState>()
            .register::<HostLatency>()
            .register::<HostAudioPorts>();
    }
}

/// The channels of each audio port, and which port is the main one.
#[derive(Clone, Debug, Default)]
struct Layout {
    inputs: Vec<usize>,
    outputs: Vec<usize>,
    main_input: usize,
    main_output: usize,
}

type Stopped = StoppedPluginAudioProcessor<Clap>;

enum Request {
    Open {
        path: String,
        id: String,
        state: Vec<u8>,
        name: String,
        reply: Sender<Result<(bool, Layout), String>>,
    },
    Activate {
        rate: u32,
        old: Option<Stopped>,
        reply: Sender<Result<(Stopped, u32), String>>,
    },
    Edit,
}

fn reply(tag: u8, payload: &[u8]) {
    if wire::send(&mut io::stdout().lock(), tag, payload).is_err() {
        std::process::exit(0);
    }
}

fn host() -> i32 {
    // A panic anywhere ends the process, like a crash would; the player
    // then turns the plugin off.
    std::panic::set_hook(Box::new(|_| std::process::exit(101)));
    // SAFETY: plain Win32 call without pointers.
    #[cfg(windows)]
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let (sender, requests) = mpsc::channel();
    if std::thread::Builder::new()
        .name("clap-audio".into())
        .spawn(move || serve(&sender))
        .is_err()
    {
        return 1;
    }
    main_loop(&requests);
    0
}

/// The audio side: reads every request, runs the audio itself and passes
/// the rest to the main thread.
fn serve(main: &Sender<Request>) {
    let mut input = io::stdin().lock();
    let mut layout = Layout::default();
    let mut audio: Option<Audio> = None;
    let mut samples = Vec::new();
    loop {
        // The player closed the pipe: it quit or removed this plugin.
        let Ok((tag, payload)) = wire::receive(&mut input) else {
            std::process::exit(0);
        };
        let mut reader = wire::Reader(&payload);
        match tag {
            wire::OPEN => {
                let (Some(path), Some(id), Some(state)) =
                    (reader.str(), reader.str(), reader.bytes())
                else {
                    reply(wire::ERROR, b"Damaged request.");
                    continue;
                };
                let (sender, result) = mpsc::channel();
                let request = Request::Open {
                    path,
                    id,
                    state: state.to_vec(),
                    name: reader.str().unwrap_or_default(),
                    reply: sender,
                };
                match ask(main, request, &result) {
                    Ok((editor, ports)) => {
                        layout = ports;
                        reply(wire::OPENED, &wire::Writer::default().u32(editor.into()).0);
                    }
                    Err(error) => reply(wire::ERROR, error.as_bytes()),
                }
            }
            wire::ACTIVATE => {
                let (Some(rate), Some(channels)) = (reader.u32(), reader.u32()) else {
                    reply(wire::ERROR, b"Damaged request.");
                    continue;
                };
                let old = audio.take().map(Audio::stop);
                let (sender, result) = mpsc::channel();
                let request = Request::Activate {
                    rate,
                    old,
                    reply: sender,
                };
                match ask(main, request, &result) {
                    Ok((stopped, latency)) => {
                        audio = Some(Audio::new(stopped, layout.clone(), channels as usize));
                        reply(wire::ACTIVATED, &wire::Writer::default().u32(latency).0);
                    }
                    Err(error) => reply(wire::ERROR, error.as_bytes()),
                }
            }
            wire::PROCESS => {
                let Some(audio) = audio.as_mut() else {
                    reply(wire::ERROR, b"The plugin is not active.");
                    continue;
                };
                let count = payload.len() / 4;
                if count % audio.channels != 0 || count > MAX_FRAMES * audio.channels {
                    reply(wire::ERROR, b"Damaged block.");
                    continue;
                }
                samples.resize(count, 0.0);
                reader.samples(&mut samples);
                match audio.process(&mut samples) {
                    Ok(()) => reply(wire::AUDIO, &wire::Writer::default().samples(&samples).0),
                    Err(error) => reply(wire::ERROR, error.as_bytes()),
                }
            }
            wire::RESET => {
                if let Some(audio) = audio.as_mut() {
                    audio.processor.reset();
                }
            }
            wire::EDIT => {
                let _ = main.send(Request::Edit);
            }
            _ => reply(wire::ERROR, b"Unknown request."),
        }
    }
}

fn ask<T>(
    main: &Sender<Request>,
    request: Request,
    result: &Receiver<Result<T, String>>,
) -> Result<T, String> {
    if main.send(request).is_err() {
        std::process::exit(0);
    }
    result.recv().unwrap_or_else(|_| std::process::exit(0))
}

struct Audio {
    processor: PluginAudioProcessor<Clap>,
    layout: Layout,
    channels: usize,
    inputs: Vec<Vec<Vec<f32>>>,
    outputs: Vec<Vec<Vec<f32>>>,
    input_ports: AudioPorts,
    output_ports: AudioPorts,
    steady: u64,
}

impl Audio {
    fn new(processor: Stopped, layout: Layout, channels: usize) -> Self {
        let buffers = |ports: &[usize]| -> Vec<Vec<Vec<f32>>> {
            ports
                .iter()
                .map(|&count| vec![vec![0.0; MAX_FRAMES]; count])
                .collect()
        };
        let ports = |list: &[usize]| AudioPorts::with_capacity(list.iter().sum(), list.len());
        Self {
            processor: processor.into(),
            inputs: buffers(&layout.inputs),
            outputs: buffers(&layout.outputs),
            input_ports: ports(&layout.inputs),
            output_ports: ports(&layout.outputs),
            layout,
            channels,
            steady: 0,
        }
    }

    fn stop(self) -> Stopped {
        self.processor.into_stopped()
    }

    fn process(&mut self, samples: &mut [f32]) -> Result<(), String> {
        let channels = self.channels;
        let frames = samples.len() / channels;
        if frames == 0 {
            return Ok(());
        }
        for (index, port) in self.inputs.iter_mut().enumerate() {
            for (channel, buffer) in port.iter_mut().enumerate() {
                let buffer = &mut buffer[..frames];
                // A mono source feeds every channel of a wider input.
                let source = if channels == 1 { 0 } else { channel };
                if index == self.layout.main_input && source < channels {
                    for (frame, sample) in buffer.iter_mut().enumerate() {
                        *sample = samples[frame * channels + source];
                    }
                } else {
                    buffer.fill(0.0);
                }
            }
        }
        let processor = self
            .processor
            .ensure_processing_started()
            .map_err(|error| format!("The plugin could not start processing: {error}"))?;
        let inputs = self
            .input_ports
            .with_input_buffers(self.inputs.iter_mut().map(|port| {
                AudioPortBuffer {
                    latency: 0,
                    channels: AudioPortBufferType::f32_input_only(
                        port.iter_mut()
                            .map(|buffer| InputChannel::variable(&mut buffer[..frames])),
                    ),
                }
            }));
        let mut outputs = self
            .output_ports
            .with_output_buffers(self.outputs.iter_mut().map(|port| AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_output_only(
                    port.iter_mut().map(|buffer| &mut buffer[..frames]),
                ),
            }));
        processor
            .process(
                &inputs,
                &mut outputs,
                &InputEvents::empty(),
                &mut OutputEvents::void(),
                Some(self.steady),
                None,
            )
            .map_err(|error| format!("The plugin failed to process audio: {error}"))?;
        self.steady += frames as u64;
        let output = &self.outputs[self.layout.main_output];
        for channel in 0..channels {
            // A mono output feeds both sides of a stereo source. Channels the
            // plugin lacks pass through.
            let source = match output.len() {
                width if channel < width => channel,
                1 if channel == 1 => 0,
                _ => continue,
            };
            for (frame, sample) in output[source][..frames].iter().enumerate() {
                samples[frame * channels + channel] = *sample;
            }
        }
        Ok(())
    }
}

thread_local! {
    static CLOSE: Cell<bool> = const { Cell::new(false) };
    static SIZED: Cell<Option<(u32, u32)>> = const { Cell::new(None) };
}

/// Plugin editors are embedded in Win32 windows. Other systems run plugins
/// without an editor.
#[cfg(windows)]
type EditorWindow = HWND;
#[cfg(not(windows))]
type EditorWindow = ();

struct Editor {
    gui: PluginGui,
    #[cfg_attr(not(windows), allow(dead_code))]
    window: Option<EditorWindow>,
    resizable: bool,
}

/// The main side: owns the plugin, answers the audio side's requests and
/// keeps the editor window's messages flowing.
fn main_loop(requests: &Receiver<Request>) {
    let mut instance: Option<PluginInstance<Clap>> = None;
    let mut editor: Option<Editor> = None;
    let mut name = String::new();
    let mut state_check = Instant::now();
    loop {
        // SAFETY: waits for window messages or the timeout.
        #[cfg(windows)]
        unsafe {
            MsgWaitForMultipleObjects(None, false, 10, QS_ALLINPUT);
        }
        #[cfg(not(windows))]
        std::thread::sleep(Duration::from_millis(10));
        pump_messages();
        loop {
            let request = match requests.try_recv() {
                Ok(request) => request,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => std::process::exit(0),
            };
            match request {
                Request::Open {
                    path,
                    id,
                    state,
                    name: title,
                    reply,
                } => {
                    let result = open(&path, &id, &state).map(|(plugin, editor, layout)| {
                        instance = Some(plugin);
                        (editor, layout)
                    });
                    name = title;
                    let _ = reply.send(result);
                }
                Request::Activate { rate, old, reply } => {
                    let result = match &mut instance {
                        Some(plugin) => activate(plugin, rate, old),
                        None => Err("The plugin is not loaded.".into()),
                    };
                    let _ = reply.send(result);
                }
                Request::Edit => match (&mut instance, &editor) {
                    (_, Some(open)) => {
                        #[cfg(not(windows))]
                        let _ = open;
                        #[cfg(windows)]
                        if let Some(window) = open.window {
                            // SAFETY: the window belongs to this thread.
                            let _ = unsafe { SetForegroundWindow(window) };
                        }
                    }
                    (Some(plugin), None) => match open_editor(plugin, &name) {
                        Ok(opened) => editor = Some(opened),
                        Err(error) => reply(wire::NOTICE, error.as_bytes()),
                    },
                    (None, None) => reply(wire::NOTICE, b"The plugin is not loaded."),
                },
            }
        }
        let Some(plugin) = &mut instance else {
            continue;
        };
        if plugin.access_shared_handler(|shared| shared.callback.swap(false, Relaxed)) {
            plugin.call_on_main_thread_callback();
        }
        // While active, the next block applies parameter changes.
        if plugin.access_shared_handler(|shared| shared.flush.swap(false, Relaxed))
            && let Some(mut handle) = plugin.inactive_plugin_handle()
            && let Some(params) = handle.get_extension::<PluginParams>()
        {
            params.flush(
                &mut handle,
                &InputEvents::empty(),
                &mut OutputEvents::void(),
            );
        }
        let closed = CLOSE.take() | plugin.access_shared_handler(|s| s.closed.swap(false, Relaxed));
        if closed && let Some(open) = editor.take() {
            close_editor(plugin, open);
            send_state(plugin);
            reply(wire::EDITOR_CLOSED, &[]);
        }
        if let Some(open) = &editor {
            let requested = plugin.access_shared_handler(|shared| {
                shared
                    .resize
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
            });
            #[cfg(windows)]
            if let (Some(size), Some(window)) = (requested, open.window) {
                resize_client(window, size);
            }
            #[cfg(not(windows))]
            let _ = requested;
            if let Some((width, height)) = SIZED.take()
                && open.resizable
            {
                let handle = plugin.plugin_handle();
                let size = GuiSize { width, height };
                let size = open.gui.adjust_size(&handle, size).unwrap_or(size);
                let _ = open.gui.set_size(&handle, size);
            }
        }
        if state_check.elapsed() >= Duration::from_secs(1) {
            state_check = Instant::now();
            if plugin.access_handler(|main| main.dirty.replace(false)) {
                send_state(plugin);
            }
        }
    }
}

fn open(
    path: &str,
    id: &str,
    state: &[u8],
) -> Result<(PluginInstance<Clap>, bool, Layout), String> {
    // SAFETY: see `list`.
    let entry = unsafe { PluginEntry::load(path) }
        .map_err(|error| format!("The plugin file could not be loaded: {error}"))?;
    let info = HostInfo::new(
        "Rust Player",
        "Rust Player",
        "https://github.com/AikasAcc/rust-player",
        env!("CARGO_PKG_VERSION"),
    )
    .map_err(|error| error.to_string())?;
    let id = CString::new(id).map_err(|error| error.to_string())?;
    let mut plugin = PluginInstance::<Clap>::new(
        |_| Shared::default(),
        |shared| MainThread {
            dirty: Cell::new(false),
            _shared: shared,
        },
        &entry,
        &id,
        &info,
    )
    .map_err(|error| format!("The plugin could not start: {error}"))?;
    let mut handle = plugin.plugin_handle();
    if !state.is_empty()
        && let Some(saved) = handle.get_extension::<PluginState>()
    {
        let _ = saved.load(&handle, &mut &state[..]);
    }
    let layout = layout(&mut handle)?;
    let editor = handle.get_extension::<PluginGui>().is_some_and(|gui| {
        [false, true].into_iter().any(|is_floating| {
            gui.is_api_supported(
                &handle,
                GuiConfiguration {
                    api_type: GuiApiType::WIN32,
                    is_floating,
                },
            )
        })
    });
    Ok((plugin, editor, layout))
}

fn layout(handle: &mut PluginMainThreadHandle) -> Result<Layout, String> {
    let ports = handle
        .get_extension::<PluginAudioPorts>()
        .ok_or("The plugin has no audio inputs or outputs.")?;
    let mut buffer = AudioPortInfoBuffer::new();
    let mut side = |is_input: bool| {
        let mut channels = Vec::new();
        let mut main = None;
        for index in 0..ports.count(handle, is_input).min(16) {
            if let Some(info) = ports.get(handle, index, is_input, &mut buffer) {
                if main.is_none() && info.flags.contains(AudioPortFlags::IS_MAIN) {
                    main = Some(channels.len());
                }
                channels.push((info.channel_count as usize).min(32));
            }
        }
        let main = main.unwrap_or(0);
        (channels, main)
    };
    let (inputs, main_input) = side(true);
    let (outputs, main_output) = side(false);
    if inputs.get(main_input).is_none_or(|&count| count == 0) {
        return Err("The plugin takes no audio input, so it is not an effect.".into());
    }
    if outputs.get(main_output).is_none_or(|&count| count == 0) {
        return Err("The plugin has no audio output.".into());
    }
    Ok(Layout {
        inputs,
        outputs,
        main_input,
        main_output,
    })
}

fn activate(
    plugin: &mut PluginInstance<Clap>,
    rate: u32,
    old: Option<Stopped>,
) -> Result<(Stopped, u32), String> {
    if let Some(old) = old {
        plugin.deactivate(old);
    }
    let configuration = PluginAudioConfiguration {
        sample_rate: f64::from(rate),
        min_frames_count: 1,
        max_frames_count: MAX_FRAMES as u32,
    };
    let processor = plugin
        .activate(|_, _| (), configuration)
        .map_err(|error| format!("The plugin could not start at {rate} Hz: {error}"))?;
    let handle = plugin.plugin_handle();
    let latency = handle
        .get_extension::<PluginLatency>()
        .map_or(0, |latency| latency.get(&handle));
    Ok((processor, latency))
}

fn send_state(plugin: &mut PluginInstance<Clap>) {
    let handle = plugin.plugin_handle();
    let Some(saved) = handle.get_extension::<PluginState>() else {
        return;
    };
    let mut state = Vec::new();
    if saved.save(&handle, &mut state).is_ok() {
        reply(wire::STATE, &state);
    }
}

#[cfg(not(windows))]
fn pump_messages() {}

#[cfg(windows)]
fn pump_messages() {
    let mut message = MSG::default();
    // SAFETY: the usual message loop for this thread's windows.
    unsafe {
        while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

#[cfg(windows)]
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_CLOSE => {
            CLOSE.set(true);
            LRESULT(0)
        }
        WM_SIZE => {
            // Minimizing reports a zero size; the plugin keeps its own.
            let width = (lparam.0 & 0xffff) as u32;
            let height = ((lparam.0 >> 16) & 0xffff) as u32;
            if width > 0 && height > 0 {
                SIZED.set(Some((width, height)));
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            // SAFETY: Windows passes the suggested window rectangle here.
            let rect = unsafe { &*(lparam.0 as *const RECT) };
            // SAFETY: the window belongs to this thread.
            let _ = unsafe {
                SetWindowPos(
                    window,
                    None,
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
            LRESULT(0)
        }
        // SAFETY: the default handling for everything else.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

#[cfg(not(windows))]
fn open_editor(_plugin: &mut PluginInstance<Clap>, _title: &str) -> Result<Editor, String> {
    Err("Plugin editors are only available on Windows.".into())
}

#[cfg(windows)]
fn open_editor(plugin: &mut PluginInstance<Clap>, title: &str) -> Result<Editor, String> {
    let handle = plugin.plugin_handle();
    let gui = handle
        .get_extension::<PluginGui>()
        .ok_or("This plugin has no editor.")?;
    let embedded = GuiConfiguration {
        api_type: GuiApiType::WIN32,
        is_floating: false,
    };
    if !gui.is_api_supported(&handle, embedded) {
        let floating = GuiConfiguration {
            is_floating: true,
            ..embedded
        };
        gui.create(&handle, floating)
            .map_err(|_| "The plugin editor could not be opened.")?;
        if let Ok(title) = CString::new(title) {
            gui.suggest_title(&handle, &title);
        }
        gui.show(&handle)
            .map_err(|_| "The plugin editor could not be shown.")?;
        return Ok(Editor {
            gui,
            window: None,
            resizable: false,
        });
    }
    gui.create(&handle, embedded)
        .map_err(|_| "The plugin editor could not be opened.")?;
    let resizable = gui.can_resize(&handle);
    let Some(window) = create_window(title, resizable) else {
        gui.destroy(&handle);
        return Err("The editor window could not be created.".into());
    };
    // SAFETY: the window was just created on this thread.
    let dpi = unsafe { GetDpiForWindow(window) }.max(96);
    let _ = gui.set_scale(&handle, f64::from(dpi) / 96.0);
    let size = gui.get_size(&handle).unwrap_or(GuiSize {
        width: 640,
        height: 480,
    });
    resize_client(window, size);
    // SAFETY: the window lives until the editor is destroyed.
    let parented = unsafe {
        gui.set_parent(
            &handle,
            ClapWindow::from_win32_hwnd(window.0 as *mut c_void),
        )
    };
    if parented.is_err() || gui.show(&handle).is_err() {
        gui.destroy(&handle);
        // SAFETY: the window belongs to this thread.
        let _ = unsafe { DestroyWindow(window) };
        return Err("The plugin editor could not be shown.".into());
    }
    // SAFETY: the window belongs to this thread.
    unsafe {
        let _ = ShowWindow(window, SW_SHOW);
        let _ = SetForegroundWindow(window);
    }
    Ok(Editor {
        gui,
        window: Some(window),
        resizable,
    })
}

fn close_editor(plugin: &mut PluginInstance<Clap>, editor: Editor) {
    let handle = plugin.plugin_handle();
    let _ = editor.gui.hide(&handle);
    editor.gui.destroy(&handle);
    #[cfg(windows)]
    if let Some(window) = editor.window {
        // SAFETY: the window belongs to this thread.
        let _ = unsafe { DestroyWindow(window) };
    }
    SIZED.set(None);
}

#[cfg(windows)]
fn create_window(title: &str, resizable: bool) -> Option<HWND> {
    let class = w!("RustPlayerClapEditor");
    // SAFETY: registers a window class for this process and creates a
    // top-level window from it; both stay on this thread.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let description = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module.into(),
            lpszClassName: class,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        // A second editor reuses the class registered for the first.
        RegisterClassW(&description);
        let style = if resizable {
            WS_OVERLAPPEDWINDOW
        } else {
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX
        };
        let window = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            &HSTRING::from(title),
            style | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            640,
            480,
            None,
            None,
            module,
            None,
        );
        (window.0 != 0).then_some(window)
    }
}

/// Sizes the window so its inside matches the plugin's editor.
#[cfg(windows)]
fn resize_client(window: HWND, size: GuiSize) {
    // SAFETY: reads the window's own styles and resizes it.
    unsafe {
        let style = WINDOW_STYLE(GetWindowLongPtrW(window, GWL_STYLE) as u32);
        let extended = WINDOW_EX_STYLE(GetWindowLongPtrW(window, GWL_EXSTYLE) as u32);
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: size.width.min(8192) as i32,
            bottom: size.height.min(8192) as i32,
        };
        let _ = AdjustWindowRectEx(&mut rect, style, false, extended);
        let _ = SetWindowPos(
            window,
            None,
            0,
            0,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

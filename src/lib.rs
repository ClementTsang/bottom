//! A customizable cross-platform graphical process/system monitor for the
//! terminal. Supports Linux, macOS, and Windows. Inspired by gtop, gotop, and
//! htop.
//!
//! **Note:** The following documentation is primarily intended for people to
//! refer to for development purposes rather than the actual usage of the
//! application. If you are instead looking for documentation regarding the
//! *usage* of bottom, refer to [here](https://bottom.pages.dev/stable/).

pub(crate) mod app;
pub(crate) mod components;
mod utils {
    pub(crate) mod cancellation_token;
    pub(crate) mod conversion;
    pub(crate) mod data_units;
    pub(crate) mod general;
    pub(crate) mod input;
    pub(crate) mod int_hash;
    pub(crate) mod logging;
    pub(crate) mod natural_sort;
    pub(crate) mod process_killer;
    pub(crate) mod strings;
}
pub(crate) mod canvas;
pub(crate) mod collection;
pub(crate) mod constants;
pub(crate) mod event;
pub mod options;
pub mod widgets;

use std::{
    boxed::Box,
    io::{Stdout, Write, stderr, stdout},
    panic::{self, PanicHookInfo},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use app::{App, AppConfigFields, DataFilters, layout_manager::UsedWidgets};
use crossterm::{
    cursor::Show,
    event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEventKind, KeyboardEnhancementFlags, MouseEventKind,
        PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags, poll, read,
    },
    execute,
    terminal::{
        EnterAlternateScreen, LeaveAlternateScreen, SetTitle, disable_raw_mode, enable_raw_mode,
    },
};
use event::{BottomEvent, CollectionThreadEvent, handle_key_event_or_break, handle_mouse_event};
use options::{args, get_or_create_config, init_app};
use ratatui::{Terminal, prelude::Backend};
use ratatui_crossterm::CrosstermBackend;
#[allow(unused_imports, reason = "this is needed if logging is enabled")]
use utils::logging::*;
use utils::{cancellation_token::CancellationToken, conversion::*};

use crate::{app::TerminalFeatures, collection::Data, options::get_terminal_title};

// Used for heap allocation debugging purposes.
// #[global_allocator]
// static ALLOC: dhat::Alloc = dhat::Alloc;

#[cfg(all(feature = "musl_alloc", target_os = "linux", target_env = "musl"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// Try drawing. If not, clean up the terminal and return an error.
fn try_drawing(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>, app: &mut App, painter: &mut canvas::Painter,
) -> anyhow::Result<()> {
    if let Err(err) = painter.draw_data(terminal, app) {
        cleanup_terminal(terminal, app.terminal_features);
        Err(err.into())
    } else {
        Ok(())
    }
}

/// Clean up the terminal before returning it to the user. Note that this will
/// not error if any cleanup step fails, for simplicity's sake, though it will
/// warn if some more important steps fail.
fn cleanup_terminal(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>, terminal_features: TerminalFeatures,
) {
    if let Err(err) = disable_raw_mode() {
        eprintln!("Failed to disable raw mode: {err:?}");
    };

    let stdout_val = terminal.backend_mut();

    if let Err(err) = stdout_val.show_cursor() {
        eprintln!("Failed to re-enable cursor: {err:?}");
    }

    if terminal_features.mouse_capture_enabled {
        let _ = execute!(stdout_val, DisableMouseCapture);
    }

    if terminal_features.bracketed_paste_enabled {
        let _ = execute!(stdout_val, DisableBracketedPaste);
    }

    let _ = execute!(stdout_val, PopKeyboardEnhancementFlags);
    let _ = execute!(stdout_val, LeaveAlternateScreen);

    if terminal_features.custom_name_enabled {
        // Reset terminal window title to default (blank apparently does so).
        if let Err(err) = execute!(stdout_val, SetTitle("")) {
            eprintln!("Failed to reset terminal title: {err:?}");
        }
    }
}

/// Whether to enable the keyboard enhancement flags to report all keys. Required
/// for Caps Lock detection via Kitty protocol.
fn build_keyboard_enhancement_flags(report_all_keys: bool) -> KeyboardEnhancementFlags {
    if report_all_keys {
        KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
            | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
    } else {
        KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
    }
}

/// Report all keys as escape codes while keys are used as keybinds, if the
/// terminal supports the kitty keyboard protocol. Only changes the flags if
/// text entry started or stopped.
fn update_keyboard_enhancement_flags(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>, app: &App, was_in_text_field: bool,
) {
    let is_in_text_field = app.is_in_text_field();

    if app.terminal_features.kitty_keyboard_enabled && is_in_text_field != was_in_text_field {
        let _ = execute!(
            terminal.backend_mut(),
            PopKeyboardEnhancementFlags,
            PushKeyboardEnhancementFlags(build_keyboard_enhancement_flags(!is_in_text_field))
        );
    }
}

/// Whether the key is a modifier or lock key on its own, which the kitty
/// protocol reports in all-keys mode.
fn is_modifier_or_lock_key(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Modifier(_) | KeyCode::CapsLock | KeyCode::NumLock | KeyCode::ScrollLock
    )
}

/// Check and report to the user via stderr if the current environment is not a
/// terminal. Returns whether it is a terminal as well.
fn check_if_terminal() -> bool {
    use crossterm::tty::IsTty;

    let is_tty = stdout().is_tty();
    if !is_tty {
        eprintln!(
            "Warning: bottom is not being output to a terminal. Things might not work properly."
        );
        eprintln!("If you're stuck, press 'q', 'Q', or 'Ctrl-c' to quit the program.");
        stderr().flush().expect("should succeed in flushing stderr");
        thread::sleep(Duration::from_secs(1));
    }

    is_tty
}

/// This manually resets stdout back to normal state; you probably only want to
/// call this in the case of a panic.
pub fn reset_stdout() {
    let mut stdout_val = stdout();
    let _ = disable_raw_mode();
    let _ = execute!(stdout_val, Show);
    let _ = execute!(stdout_val, DisableMouseCapture);
    let _ = execute!(stdout_val, DisableBracketedPaste);
    let _ = execute!(stdout_val, PopKeyboardEnhancementFlags);
    let _ = execute!(stdout_val, LeaveAlternateScreen);
    // We unconditionally reset the terminal title back to the default here by
    // doing this.
    let _ = execute!(stdout_val, SetTitle(""));
}

/// A panic hook to properly restore the terminal in the case of a panic.
/// Originally based on [spotify-tui's implementation](https://github.com/Rigellute/spotify-tui/blob/master/src/main.rs).
fn panic_hook(panic_info: &PanicHookInfo<'_>) {
    let msg = match panic_info.payload().downcast_ref::<&'static str>() {
        Some(s) => *s,
        None => match panic_info.payload().downcast_ref::<String>() {
            Some(s) => &s[..],
            None => "Box<Any>",
        },
    };

    let backtrace = format!("{:?}", std::backtrace::Backtrace::capture());

    reset_stdout();

    // Print stack trace. Must be done after! Ignore write errors, as `println!`
    // would panic inside this hook (and abort) if the terminal is gone.
    if let Some(panic_info) = panic_info.location() {
        let _ = writeln!(
            stdout(),
            "thread '<unnamed>' panicked at '{msg}', {panic_info}\n\r{backtrace}"
        );
    }

    // TODO: Might be cleaner in the future to use a cancellation token, but
    // that causes some fun issues with lifetimes; for now if it panics then
    // shut down the main program entirely ASAP.
    std::process::exit(1);
}

/// Create a thread to poll for user inputs and forward them to the main thread.
fn create_input_thread(
    sender: Sender<BottomEvent>, cancellation_token: Arc<CancellationToken>,
    app_config_fields: &AppConfigFields,
) -> JoinHandle<()> {
    let keys_disabled = app_config_fields.disable_keys;

    thread::spawn(move || {
        let mut mouse_timer = Instant::now();

        loop {
            // We don't block.
            if let Some(is_terminated) = cancellation_token.try_check()
                && is_terminated
            {
                break;
            }

            if let Ok(poll) = poll(Duration::from_millis(20))
                && poll
                && let Ok(event) = read()
            {
                match event {
                    Event::Resize(_, _) => {
                        // TODO: Might want to debounce this in the future, or
                        // take into account the actual
                        // resize values. Maybe we want
                        // to keep the current implementation in case the
                        // resize event might not fire...
                        // not sure.

                        if sender.send(BottomEvent::Resize).is_err() {
                            break;
                        }
                    }
                    Event::Paste(paste) => {
                        if sender.send(BottomEvent::PasteEvent(paste)).is_err() {
                            break;
                        }
                    }
                    Event::Key(key)
                        if !keys_disabled
                            && key.kind == KeyEventKind::Press
                            && !is_modifier_or_lock_key(key.code) =>
                    {
                        // For now, we only care about key down events. This may
                        // change in the future.
                        if sender.send(BottomEvent::KeyInput(key)).is_err() {
                            break;
                        }
                    }
                    Event::Mouse(mouse) => match mouse.kind {
                        MouseEventKind::Moved | MouseEventKind::Drag(..) => {}
                        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                            if Instant::now().duration_since(mouse_timer).as_millis() >= 20 {
                                if sender.send(BottomEvent::MouseInput(mouse)).is_err() {
                                    break;
                                }
                                mouse_timer = Instant::now();
                            }
                        }
                        _ => {
                            if sender.send(BottomEvent::MouseInput(mouse)).is_err() {
                                break;
                            }
                        }
                    },
                    Event::Key(_) => {}
                    Event::FocusGained => {}
                    Event::FocusLost => {}
                }
            }
        }
    })
}

/// Create a thread to handle data collection.
fn create_collection_thread(
    sender: Sender<BottomEvent>, control_receiver: Receiver<CollectionThreadEvent>,
    cancellation_token: Arc<CancellationToken>, app_config_fields: &AppConfigFields,
    filters: DataFilters, used_widget_set: UsedWidgets,
) -> JoinHandle<()> {
    let use_current_cpu_total = app_config_fields.use_current_cpu_total;
    let unnormalized_cpu = app_config_fields.unnormalized_cpu;
    let show_average_cpu = app_config_fields.show_average_cpu;
    let update_sleep = app_config_fields.update_rate;
    let process_data_request_kind = app_config_fields.process_data_request_kind;
    #[cfg(feature = "zfs")]
    let get_arc_free = app_config_fields.free_arc;
    let include_unmounted_disks =
        app_config_fields.disk_show_unmounted || app_config_fields.disk_io_graph_show_unmounted;

    thread::spawn(move || {
        let mut data_collector = collection::DataCollector::new(filters);

        data_collector.set_collection(used_widget_set);
        data_collector.set_use_current_cpu_total(use_current_cpu_total);
        data_collector.set_unnormalized_cpu(unnormalized_cpu);
        data_collector.set_show_average_cpu(show_average_cpu);
        data_collector.set_process_data_request_kind(process_data_request_kind);
        #[cfg(feature = "zfs")]
        data_collector.set_free_arc_mem(get_arc_free);
        data_collector.set_include_unmounted_disks(include_unmounted_disks);

        data_collector.update_data();
        data_collector.data = Data::default();

        // Tiny sleep I guess? To go between the first update above and the
        // first update in the loop.
        std::thread::sleep(Duration::from_millis(5));

        loop {
            // Check once at the very top... don't block though.
            if let Some(is_terminated) = cancellation_token.try_check()
                && is_terminated
            {
                break;
            }

            if let Ok(message) = control_receiver.try_recv() {
                // trace!("Received message in collection thread: {message:?}");
                match message {
                    CollectionThreadEvent::Reset => {
                        data_collector.data.cleanup();
                    }
                }
            }

            data_collector.update_data();

            // Yet another check to bail if needed... do not block!
            if let Some(is_terminated) = cancellation_token.try_check()
                && is_terminated
            {
                break;
            }

            let event = BottomEvent::Update(Box::from(data_collector.data));
            data_collector.data = Data::default();

            if sender.send(event).is_err() {
                break;
            }

            // Sleep while allowing for interruptions...
            if cancellation_token.sleep_with_cancellation(Duration::from_millis(update_sleep)) {
                break;
            }
        }
    })
}

/// Main code to call to start bottom.
#[inline]
pub fn start_bottom(enable_error_hook: &mut bool) -> anyhow::Result<()> {
    // let _profiler = dhat::Profiler::new_heap();
    let args = args::get_args();

    #[cfg(feature = "logging")]
    {
        if let Err(err) = init_logger(
            log::LevelFilter::Debug,
            Some(std::ffi::OsStr::new("debug.log")),
        ) {
            println!("Issue initializing logger: {err}");
        }
    }

    // Read from config file.
    let config = get_or_create_config(args.general.config.as_deref())?;

    // Get a possible app title. We do this here to avoid having to store it.
    let title = get_terminal_title(&args, &config);

    // Create the "app" and initialize a bunch of stuff.
    let (mut app, widget_layout, styling) = init_app(args, config)?;

    // Create painter and set colours.
    let mut painter = canvas::Painter::init(widget_layout, styling)?;

    // Check if the current environment is in a terminal.
    let is_terminal = check_if_terminal();

    let cancellation_token = Arc::new(CancellationToken::default());
    let (sender, receiver) = mpsc::channel();

    // Set up the event loop thread; we set this up early to speed up
    // first-time-to-data.
    let (collection_thread_ctrl_sender, collection_thread_ctrl_receiver) = mpsc::channel();
    let _collection_thread = create_collection_thread(
        sender.clone(),
        collection_thread_ctrl_receiver,
        cancellation_token.clone(),
        &app.app_config_fields,
        app.filters.clone(),
        app.used_widgets,
    );

    // This must be checked before the input thread starts, as the query reads
    // the terminal's response from the same input.
    let kitty_keyboard_enabled =
        is_terminal && crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false);

    // Set up the input handling loop thread.
    let _input_thread = create_input_thread(
        sender.clone(),
        cancellation_token.clone(),
        &app.app_config_fields,
    );

    // Set up the cleaning loop thread.
    let _cleaning_thread = {
        let cancellation_token = cancellation_token.clone();
        let cleaning_sender = sender.clone();
        let offset_wait = Duration::from_millis(app.app_config_fields.retention_ms + 60000);
        thread::spawn(move || {
            loop {
                if cancellation_token.sleep_with_cancellation(offset_wait) {
                    break;
                }

                if cleaning_sender.send(BottomEvent::Clean).is_err() {
                    break;
                }
            }
        })
    };

    // Set up tui and crossterm
    *enable_error_hook = true;

    let mut stdout_val = stdout();
    let mut terminal_features = TerminalFeatures::default();

    match title {
        Some(Ok(title)) => match execute!(stdout_val, SetTitle(title)) {
            Ok(_) => {
                terminal_features.custom_name_enabled = true;
            }
            Err(err) => {
                eprintln!("Failed to set terminal title: {err:?}");
            }
        },
        Some(Err(err)) => {
            eprintln!("{err:?}");
        }
        None => {}
    }

    execute!(stdout_val, EnterAlternateScreen)?;

    // I think it's fine to just swallow the error here.
    //
    // Note that this must be done after entering the alternate screen,
    // as terminals may keep a separate keyboard enhancement flag stack
    // per "screen".
    terminal_features.kitty_keyboard_enabled = kitty_keyboard_enabled;
    let _ = execute!(
        stdout_val,
        PushKeyboardEnhancementFlags(build_keyboard_enhancement_flags(kitty_keyboard_enabled))
    );

    // Note that some operating systems (basically Windows 8.1 and older) don't
    // support this, so we'll catch the error, but not outright fail.
    // For more info, see https://github.com/ClementTsang/bottom/issues/2277 and
    // https://github.com/helix-editor/helix/discussions/9025.
    match execute!(stdout_val, EnableBracketedPaste) {
        Err(err) if err.kind() == std::io::ErrorKind::Unsupported => {
            terminal_features.bracketed_paste_enabled = false;
        }
        Err(err) => return Err(err.into()),
        Ok(_) => {}
    }

    terminal_features.mouse_capture_enabled = !app.app_config_fields.disable_click;
    if terminal_features.mouse_capture_enabled {
        execute!(stdout_val, EnableMouseCapture)?;
    } else {
        execute!(stdout_val, DisableMouseCapture)?;
    }
    enable_raw_mode()?;

    let mut terminal = Terminal::new(CrosstermBackend::new(stdout_val))?;

    // This may fail in some environments, like tests, since it may fail to get
    // the cursor position. In that case, fall back to just manually
    // clearing it with backend.
    if terminal.clear().is_err() {
        terminal.backend_mut().clear()?;
    }

    terminal.hide_cursor()?;

    app.terminal_features = terminal_features;

    // Set panic hook
    panic::set_hook(Box::new(panic_hook));

    // Set termination hook
    ctrlc::set_handler(move || {
        // TODO: Consider using signal-hook (https://github.com/vorner/signal-hook) to handle
        // more types of signals?
        let _ = sender.send(BottomEvent::Terminate);
    })?;

    let mut first_run = true;

    // Draw once first to initialize the canvas, so it doesn't feel like it's
    // frozen.
    try_drawing(&mut terminal, &mut app, &mut painter)?;

    loop {
        if let Ok(recv) = receiver.recv() {
            match recv {
                BottomEvent::Terminate => break,
                BottomEvent::Resize => {
                    try_drawing(&mut terminal, &mut app, &mut painter)?;
                }
                BottomEvent::KeyInput(event) => {
                    // We collect this before handling the event since it can mutate after.
                    let was_in_text_field = app.is_in_text_field();
                    if handle_key_event_or_break(event, &mut app, &collection_thread_ctrl_sender) {
                        break;
                    }
                    update_keyboard_enhancement_flags(&mut terminal, &app, was_in_text_field);
                    app.update_data();
                    try_drawing(&mut terminal, &mut app, &mut painter)?;
                }
                BottomEvent::MouseInput(event) => {
                    // We collect this before handling the event since it can mutate after.
                    let was_in_text_field = app.is_in_text_field();
                    handle_mouse_event(event, &mut app);
                    update_keyboard_enhancement_flags(&mut terminal, &app, was_in_text_field);
                    app.update_data();
                    try_drawing(&mut terminal, &mut app, &mut painter)?;
                }
                BottomEvent::PasteEvent(paste) => {
                    app.handle_paste(paste);
                    app.update_data();
                    try_drawing(&mut terminal, &mut app, &mut painter)?;
                }
                BottomEvent::Update(data) => {
                    app.data_store.eat_data(data, &app.app_config_fields);

                    // This thing is required as otherwise, some widgets can't
                    // draw correctly w/o some data (or they
                    // need to be re-drawn).
                    if first_run {
                        first_run = false;
                        app.is_force_redraw = true;
                    }

                    if !app.data_store.is_frozen() {
                        // Convert all data into data for the displayed widgets.

                        if app.used_widgets.use_disk {
                            for disk in app.states.disk_state.widget_states.values_mut() {
                                disk.force_data_update();
                            }
                        }

                        if app.used_widgets.use_temp {
                            for temp in app.states.temp_state.widget_states.values_mut() {
                                temp.force_data_update();
                            }
                        }

                        if app.used_widgets.use_proc {
                            for proc in app.states.proc_state.widget_states.values_mut() {
                                proc.force_data_update();
                            }
                        }

                        if app.used_widgets.use_cpu {
                            for cpu in app.states.cpu_state.widget_states.values_mut() {
                                cpu.force_data_update();
                            }
                        }

                        app.update_data();
                        try_drawing(&mut terminal, &mut app, &mut painter)?;
                    }
                }
                BottomEvent::Clean => {
                    app.data_store
                        .clean_data(Duration::from_millis(app.app_config_fields.retention_ms));
                }
            }
        }
    }

    // I think doing it in this order is safe...
    // TODO: maybe move the cancellation token to the ctrl-c handler?
    cancellation_token.cancel();
    cleanup_terminal(&mut terminal, terminal_features);

    Ok(())
}

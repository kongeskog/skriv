//! Skriv Desktop main window view (GPUI Kit 1.2.0, Dark & Light modes, Still + Atlify UX).

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{Duration as ChronoDuration, Local, TimeZone};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::text::{TextView, TextViewStyle};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Sizable as _, TitleBar};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use gpui_updater::{UpdateStatus, Updater};
use skriv_proto::reactions::{
    FoldedMessage, QUICK_REACTIONS, ReactionChip, fold_reactions, format_outgoing_reaction,
    parse_sms_reaction,
};
use skriv_proto::{
    AttachmentMeta, Contact, DraftAttachmentMeta, Message, MessageStatus, PhoneStatus, ThreadFlags,
    ThreadSummary,
};
use skriv_store::{OutboxEntry, SearchHit};
use skriv_sync::{ConnectionState, DesktopEvent, SkrivDesktopEngine};

use crate::i18n::{Lang, tr_fmt, tr_text};
use crate::icons;
use crate::notifications;
use crate::theme::{self, MONO_FONT_FAMILY, PostPalette, ThemePreference};
use crate::updater;

const BURST_WINDOW_MS: i64 = 3 * 60_000;

// Strict overlay z-index hierarchy (GPUI deferred paint/hit-test priorities):
// popovers can NEVER paint above modals, lightboxes, or toasts.
const LAYER_POPOVER: usize = 2;
const LAYER_MODAL: usize = 10;
const LAYER_LIGHTBOX: usize = 20;
const LAYER_TOAST: usize = 30;

// Platform-native shortcut labels (Cmd on macOS, Ctrl on Windows/Linux).
#[cfg(target_os = "macos")]
const K_SEARCH: &str = "⌘K";
#[cfg(not(target_os = "macos"))]
const K_SEARCH: &str = "Ctrl+K";

#[cfg(target_os = "macos")]
const K_SEARCH_PAIR: &str = "⌘K / ⌘P";
#[cfg(not(target_os = "macos"))]
const K_SEARCH_PAIR: &str = "Ctrl+K / Ctrl+P";

#[cfg(target_os = "macos")]
const K_FIND: &str = "⌘F";
#[cfg(not(target_os = "macos"))]
const K_FIND: &str = "Ctrl+F";

#[cfg(target_os = "macos")]
const K_FIND_NEXT: &str = "⌘G";
#[cfg(not(target_os = "macos"))]
const K_FIND_NEXT: &str = "Ctrl+G";

#[cfg(target_os = "macos")]
const K_FIND_PREV: &str = "⇧⌘G";
#[cfg(not(target_os = "macos"))]
const K_FIND_PREV: &str = "Ctrl+Shift+G";

#[cfg(target_os = "macos")]
const K_NEW_MSG: &str = "⌘N";
#[cfg(not(target_os = "macos"))]
const K_NEW_MSG: &str = "Ctrl+N";

#[cfg(target_os = "macos")]
const K_RESYNC: &str = "⌘R";
#[cfg(not(target_os = "macos"))]
const K_RESYNC: &str = "Ctrl+R";

#[cfg(target_os = "macos")]
const K_ZOOM_IN: &str = "⌘+";
#[cfg(not(target_os = "macos"))]
const K_ZOOM_IN: &str = "Ctrl++";

#[cfg(target_os = "macos")]
const K_ZOOM_OUT: &str = "⌘-";
#[cfg(not(target_os = "macos"))]
const K_ZOOM_OUT: &str = "Ctrl+-";

#[cfg(target_os = "macos")]
const K_ZOOM_RESET: &str = "⌘0";
#[cfg(not(target_os = "macos"))]
const K_ZOOM_RESET: &str = "Ctrl+0";

#[cfg(target_os = "macos")]
const K_SHORTCUTS: &str = "⌘/";
#[cfg(not(target_os = "macos"))]
const K_SHORTCUTS: &str = "Ctrl+/";

#[cfg(target_os = "macos")]
const K_THEME: &str = "⇧⌘L";
#[cfg(not(target_os = "macos"))]
const K_THEME: &str = "Ctrl+Shift+L";

#[cfg(target_os = "macos")]
const K_PASTE: &str = "⌘V";
#[cfg(not(target_os = "macos"))]
const K_PASTE: &str = "Ctrl+V";

#[cfg(target_os = "macos")]
const K_ATTACH: &str = "⇧⌘A";
#[cfg(not(target_os = "macos"))]
const K_ATTACH: &str = "Ctrl+Shift+A";

#[cfg(target_os = "macos")]
const K_CYCLE_CHAT: &str = "⌥↑ / ⌥↓";
#[cfg(not(target_os = "macos"))]
const K_CYCLE_CHAT: &str = "Alt+↑ / Alt+↓";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarFilter {
    All,
    Unread,
    Archived,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModalKind {
    PairSettings,
    QuickSwitcher,
    Shortcuts,
}

#[derive(Clone)]
enum QuickJumpAction {
    Thread(i64),
    Message { thread_id: i64, msg_id: String },
    NewMessage,
    SetTheme(ThemePreference),
    Resync,
    OpenSync,
    OpenShortcuts,
}

#[derive(Clone)]
struct QuickJumpItem {
    category: &'static str,
    title: String,
    subtitle: String,
    meta: Option<String>,
    action: QuickJumpAction,
}

pub struct SkrivDesktopApp {
    rt: Arc<tokio::runtime::Runtime>,
    engine: SkrivDesktopEngine,
    connection: ConnectionState,
    phone_status: Option<PhoneStatus>,

    // Data snapshot from local SQLite mirror
    threads: Vec<ThreadSummary>,
    messages: Vec<Message>,
    contacts: Vec<Contact>,
    outbox: Vec<OutboxEntry>,
    cached_attachments: HashMap<String, PathBuf>,
    in_flight_attachments: HashSet<String>,
    pending_open_attachments: HashMap<String, (Option<String>, String)>,
    image_dims: HashMap<PathBuf, (f32, f32)>,
    image_cache: Entity<RetainAllImageCache>,
    drafts: HashMap<i64, String>,
    draft_attachments: HashMap<i64, Vec<DraftAttachmentMeta>>,
    draft_attachment_paths: HashMap<String, PathBuf>,
    in_flight_draft_attachments: HashSet<String>,
    suppress_draft_sync: bool,
    pending_composer_draft: Option<String>,
    draft_sync_gen: u64,

    // Theme & UI state
    theme_pref: ThemePreference,
    dark_mode: bool,
    ui_scale: f32,
    direct_only: bool,
    notifications_enabled: bool,
    auto_update_check: bool,
    updater: Entity<Updater>,
    dismissed_update_ver: Option<String>,
    demo_update_ver: Option<String>,
    window_active: bool,
    notif_click_tx: async_channel::Sender<i64>,
    seen_thread_last_ms: HashMap<i64, i64>,
    notified_msg_ids: HashSet<String>,
    sync_notifications_armed: bool,
    filter: SidebarFilter,
    selected_thread_id: Option<i64>,
    modal_stack: Vec<ModalKind>,
    lightbox_path: Option<PathBuf>,
    lightbox_menu_pos: Option<Point<Pixels>>,
    banner_message: Option<(String, bool)>,
    notice_gen: u64,
    composing_new: bool,
    new_recipients: Vec<String>,
    new_contact_idx: usize,
    pairing_busy: bool,
    confirm_unpair: bool,
    confirm_delete_thread: bool,
    qr_code_path: Option<PathBuf>,
    quick_jump_idx: usize,
    thread_find_open: bool,
    thread_find_hits: Vec<SearchHit>,
    thread_find_idx: usize,
    highlighted_msg_id: Option<String>,
    highlight_query: Option<String>,
    highlight_alpha: f32,
    highlight_fade_gen: u64,
    anchored_msg_id: Option<(i64, String)>,
    history_has_newer: bool,
    pending_scroll_item: Option<usize>,

    // Scroll & hover / context menu state
    messages_scroll: ScrollHandle,
    sidebar_scroll: ScrollHandle,
    quick_jump_scroll: ScrollHandle,
    new_contacts_scroll: ScrollHandle,
    pending_scroll_bottom: bool,
    last_timeline_h: Option<f32>,
    last_timeline_thread: Option<i64>,
    check_timeline_resize: bool,
    timeline_resize_scheduled: bool,
    msg_menu_id: Option<String>,
    msg_menu_confirm_delete: bool,
    thread_menu_id: Option<i64>,
    thread_menu_confirm_delete: bool,
    thread_info_open: bool,
    hdr_actions_open: bool,
    copied_key: Option<String>,
    copied_gen: u64,
    focus_handle: FocusHandle,
    modal_focus_handle: FocusHandle,
    focus_handles: RefCell<HashMap<&'static str, FocusHandle>>,

    // Inputs
    thread_find_input: Entity<InputState>,
    quick_jump_input: Entity<InputState>,
    composer_input: Entity<TextareaState>,
    new_msg_input: Entity<TextareaState>,
    ticket_input: Entity<InputState>,
    device_name_input: Entity<InputState>,
    new_recipient_input: Entity<InputState>,

    _subscriptions: Vec<Subscription>,
}

impl SkrivDesktopApp {
    pub fn new(
        rt: Arc<tokio::runtime::Runtime>,
        engine: SkrivDesktopEngine,
        events_rx: async_channel::Receiver<DesktopEvent>,
        initial_pref: ThemePreference,
        initial_scale: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let initial_dark = initial_pref.resolve_dark(window.appearance());
        let initial_scale = theme::clamp_scale(initial_scale);
        let thread_find_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr_text("Find in conversation…")));
        let quick_jump_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr_text("Search conversations, messages, or commands…"))
        });
        let composer_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(tr_text("Message…"))
                .auto_grow(1, 6)
        });
        let new_msg_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(tr_text("Write your message…"))
                .auto_grow(1, 6)
        });
        let ticket_input = cx.new(|cx| InputState::new(window, cx).placeholder("skriv-pair:…"));
        let device_name_input = cx.new(|cx| {
            let mut st = InputState::new(window, cx).placeholder(tr_text("Device name"));
            st.set_value(default_device_name(), window, cx);
            st
        });
        let new_recipient_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(tr_text("Type a name or phone number…")));

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(
            &thread_find_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.refresh_thread_find(true, Some(window), cx);
                }
                InputEvent::PressEnter { shift, .. } => {
                    // Enter steps to older matches (up the chat); Shift+Enter steps newer (down)
                    this.step_thread_find(if *shift { 1 } else { -1 }, Some(window), cx);
                }
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &quick_jump_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::Change => {
                    this.quick_jump_idx = 0;
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    this.activate_quick_jump_selection(window, cx);
                }
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &composer_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { shift: false, .. } => {
                    this.send_current_draft(window, cx);
                }
                InputEvent::Change => {
                    this.on_local_composer_changed(cx);
                    cx.notify();
                }
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &new_msg_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { shift: false, .. } => {
                    this.send_new_message(window, cx);
                }
                InputEvent::Change => {
                    this.new_contact_idx = 0;
                    cx.notify();
                }
                _ => {}
            },
        ));
        subs.push(cx.subscribe_in(
            &ticket_input,
            window,
            |this, _, ev: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.start_pairing(window, cx);
                }
            },
        ));
        subs.push(cx.subscribe_in(
            &new_recipient_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => {
                    this.add_typed_recipient(window, cx);
                }
                InputEvent::Change => {
                    this.new_contact_idx = 0;
                    cx.notify();
                }
                _ => {}
            },
        ));

        // Follow OS Dark/Light switches live when ThemePreference::System is active
        let weak_appear = cx.entity().downgrade();
        subs.push(window.observe_window_appearance(move |window, cx| {
            let _ = weak_appear.update(cx, |this, cx| {
                if this.theme_pref == ThemePreference::System {
                    let resolved = this.theme_pref.resolve_dark(window.appearance());
                    if this.dark_mode != resolved {
                        this.dark_mode = resolved;
                        theme::apply_mode(resolved, Some(window), cx);
                        cx.notify();
                    }
                }
            });
        }));

        // Capture-phase global keyboard shortcuts (works even when composer or search is focused)
        let weak_self = cx.entity().downgrade();
        subs.push(cx.intercept_keystrokes(move |ev: &KeystrokeEvent, window, cx| {
            let mut handled = false;
            let _ = weak_self.update(cx, |this, cx| {
                handled = this.handle_global_keystroke(&ev.keystroke, window, cx);
            });
            if handled {
                cx.stop_propagation();
            }
        }));

        // Track window focus so desktop notifications only fire when Skriv is unfocused
        // (or when a message arrives in a different conversation) and clear active-thread
        // notifications as soon as the user returns to the window.
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            let active = window.is_window_active();
            this.window_active = active;
            if active && !this.composing_new {
                if let Some(tid) = this.selected_thread_id {
                    notifications::clear_thread(tid);
                    if let Some(t) = this.threads.iter().find(|t| t.id == tid) {
                        if t.unread_count > 0 {
                            let engine = this.engine.clone();
                            let ts = t.last_msg_ms;
                            this.rt.spawn(async move {
                                let _ = engine.mark_thread_read(tid, ts).await;
                            });
                        }
                    }
                }
            }
            cx.notify();
        }));

        let (notif_click_tx, notif_click_rx) = async_channel::unbounded::<i64>();
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(tid) = notif_click_rx.recv().await {
                let alive = weak.update_in(cx, |this, window, cx| {
                    window.activate_window();
                    this.close_all_modals(None, cx);
                    this.select_thread(tid, Some(window), cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |weak, cx| {
            while let Ok(ev) = events_rx.recv().await {
                let alive = weak.update(cx, |this, cx| {
                    this.handle_engine_event(ev, cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        let initial_conn = if engine.is_paired() {
            ConnectionState::Connecting
        } else {
            ConnectionState::Unpaired
        };

        let image_cache = RetainAllImageCache::new(cx);
        let initial_direct_only = engine.is_direct_only();
        let initial_notifications = engine
            .store()
            .get_meta("desktop_notifications")
            .ok()
            .flatten()
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
        let initial_auto_update = engine
            .store()
            .get_meta(updater::META_AUTO_UPDATE_CHECK)
            .ok()
            .flatten()
            .map(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
            .unwrap_or(true);
        let updater_entity = updater::build_updater(engine.store().data_dir().to_path_buf(), cx);
        subs.push(cx.observe(&updater_entity, |_, _, cx| cx.notify()));
        let initial_window_active = window.is_window_active();

        let mut app = Self {
            rt,
            engine,
            connection: initial_conn,
            phone_status: None,
            threads: Vec::new(),
            messages: Vec::new(),
            contacts: Vec::new(),
            outbox: Vec::new(),
            cached_attachments: HashMap::new(),
            in_flight_attachments: HashSet::new(),
            pending_open_attachments: HashMap::new(),
            image_dims: HashMap::new(),
            image_cache,
            drafts: HashMap::new(),
            draft_attachments: HashMap::new(),
            draft_attachment_paths: HashMap::new(),
            in_flight_draft_attachments: HashSet::new(),
            suppress_draft_sync: false,
            pending_composer_draft: None,
            draft_sync_gen: 0,
            theme_pref: initial_pref,
            dark_mode: initial_dark,
            ui_scale: initial_scale,
            direct_only: initial_direct_only,
            notifications_enabled: initial_notifications,
            auto_update_check: initial_auto_update,
            updater: updater_entity,
            dismissed_update_ver: None,
            demo_update_ver: None,
            window_active: initial_window_active,
            notif_click_tx,
            seen_thread_last_ms: HashMap::new(),
            notified_msg_ids: HashSet::new(),
            sync_notifications_armed: false,
            filter: SidebarFilter::All,
            selected_thread_id: None,
            modal_stack: Vec::new(),
            lightbox_path: None,
            lightbox_menu_pos: None,
            banner_message: None,
            notice_gen: 0,
            composing_new: false,
            new_recipients: Vec::new(),
            new_contact_idx: 0,
            pairing_busy: false,
            confirm_unpair: false,
            confirm_delete_thread: false,
            qr_code_path: None,
            quick_jump_idx: 0,
            thread_find_open: false,
            thread_find_hits: Vec::new(),
            thread_find_idx: 0,
            highlighted_msg_id: None,
            highlight_query: None,
            highlight_alpha: 1.0,
            highlight_fade_gen: 0,
            anchored_msg_id: None,
            history_has_newer: false,
            pending_scroll_item: None,
            messages_scroll: ScrollHandle::new(),
            sidebar_scroll: ScrollHandle::new(),
            quick_jump_scroll: ScrollHandle::new(),
            new_contacts_scroll: ScrollHandle::new(),
            pending_scroll_bottom: true,
            last_timeline_h: None,
            last_timeline_thread: None,
            check_timeline_resize: false,
            timeline_resize_scheduled: false,
            msg_menu_id: None,
            msg_menu_confirm_delete: false,
            thread_menu_id: None,
            thread_menu_confirm_delete: false,
            thread_info_open: false,
            hdr_actions_open: false,
            copied_key: None,
            copied_gen: 0,
            focus_handle: cx.focus_handle(),
            modal_focus_handle: cx.focus_handle().tab_stop(false),
            focus_handles: RefCell::new(HashMap::new()),
            thread_find_input,
            quick_jump_input,
            composer_input,
            new_msg_input,
            ticket_input,
            device_name_input,
            new_recipient_input,
            _subscriptions: subs,
        };
        app.reload_from_store(true, cx);
        if std::env::var("SKRIV_DEMO").ok().as_deref() == Some("1") {
            app.load_demo_data(cx);
            app.connection = ConnectionState::Connected {
                phone_name: "Mudita Kompakt".into(),
                direct: true,
                rtt_ms: Some(4),
            };
            app.phone_status = Some(PhoneStatus {
                phone_name: "Mudita Kompakt".into(),
                my_number: None,
                battery_pct: Some(84),
                charging: false,
                network_type: Some("LTE".into()),
            });
            if let Ok(mode) = std::env::var("SKRIV_DEMO_THEME") {
                let pref = ThemePreference::from_meta(Some(mode.as_str()));
                app.set_theme_preference(pref, window, cx);
            }
            if let Ok(ver) = std::env::var("SKRIV_DEMO_UPDATE") {
                if !ver.trim().is_empty() {
                    app.demo_update_ver = Some(ver.trim().to_string());
                }
            }
            if let Ok(view) = std::env::var("SKRIV_DEMO_VIEW") {
                match view.as_str() {
                    "group" => app.select_thread(102, Some(window), cx),
                    "search" => {
                        app.open_quick_switcher(window, cx);
                        app.quick_jump_input
                            .update(cx, |st, cx| st.set_value("thermos", window, cx));
                    }
                    "settings" => app.open_settings_modal(window, cx),
                    _ => {}
                }
            }
        }
        for t in &app.threads {
            app.seen_thread_last_ms.insert(t.id, t.last_msg_ms);
        }
        // If we already have a synced local database, arm notifications immediately;
        // if starting fresh/unpaired, arm after the first non-empty sync snapshot so
        // historical messages never trigger a toast flood.
        app.sync_notifications_armed = !app.threads.is_empty();
        if let Some(tid) = app.selected_thread_id {
            if let Some(d) = app.drafts.get(&tid).cloned() {
                if !d.is_empty() {
                    app.pending_composer_draft = Some(d);
                }
            }
        }
        if !app.engine.is_paired() {
            app.refresh_desktop_qr(cx);
        }
        if std::env::var("SKRIV_DEMO").ok().as_deref() != Some("1")
            && updater::can_self_update()
        {
            let weak_self = cx.entity().downgrade();
            cx.spawn(async move |_, cx| {
                // Wait a few seconds after launch so startup stays instant and quiet,
                // then wake hourly so long-running sessions still check once every 24h.
                let mut wait = std::time::Duration::from_secs(6);
                loop {
                    cx.background_executor().timer(wait).await;
                    let alive = weak_self
                        .update(cx, |this, cx| {
                            if !this.auto_update_check {
                                return;
                            }
                            let idle = matches!(
                                this.updater.read(cx).status(),
                                UpdateStatus::Idle
                                    | UpdateStatus::UpToDate
                                    | UpdateStatus::Errored(_)
                            );
                            if !idle {
                                return;
                            }
                            let last_ms: i64 = this
                                .engine
                                .store()
                                .get_meta(updater::META_LAST_UPDATE_CHECK_MS)
                                .ok()
                                .flatten()
                                .and_then(|v| v.parse().ok())
                                .unwrap_or(0);
                            if updater::should_auto_check(last_ms, skriv_sync::now_ms()) {
                                this.check_for_updates(cx);
                            }
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                    wait = std::time::Duration::from_secs(3600);
                }
            })
            .detach();
        }
        app
    }

    fn on_local_composer_changed(&mut self, cx: &mut Context<Self>) {
        if self.suppress_draft_sync {
            return;
        }
        let Some(tid) = self.selected_thread_id else {
            return;
        };
        self.check_timeline_resize = true;
        let text = self.composer_input.read(cx).value().to_string();
        if text.is_empty() {
            self.drafts.remove(&tid);
        } else {
            self.drafts.insert(tid, text.clone());
        }
        // Apply to the local Loro CRDT synchronously on the UI thread so keystrokes and
        // send_current_draft::clear_local_draft are strictly causally ordered (no unordered
        // Tokio tasks can ever re-insert characters from a previously sent message).
        let _ = self
            .engine
            .store()
            .apply_local_draft(tid, &text, skriv_sync::now_ms());

        // Coalesce network syncs over Iroh (80ms) so rapid typing doesn't spawn concurrent RPCs
        self.draft_sync_gen = self.draft_sync_gen.wrapping_add(1);
        let sync_gen = self.draft_sync_gen;
        let engine = self.engine.clone();
        let rt = self.rt.clone();
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(80))
                .await;
            let should_sync = weak
                .update(cx, |this, _| this.draft_sync_gen == sync_gen)
                .unwrap_or(false);
            if should_sync {
                rt.spawn(async move {
                    let _ = engine.sync_thread_draft(tid).await;
                });
            }
        })
        .detach();
    }

    fn palette(&self) -> PostPalette {
        PostPalette::for_mode(self.dark_mode)
    }

    fn toggle_direct_only(&mut self, cx: &mut Context<Self>) {
        let next = !self.direct_only;
        self.direct_only = next;
        let engine = self.engine.clone();
        self.rt.spawn(async move {
            if let Err(err) = engine.set_direct_only(next).await {
                log::warn!("set_direct_only failed: {err:#}");
            }
        });
        cx.notify();
    }

    fn toggle_notifications(&mut self, cx: &mut Context<Self>) {
        let next = !self.notifications_enabled;
        self.notifications_enabled = next;
        let _ = self
            .engine
            .store()
            .set_meta("desktop_notifications", if next { "1" } else { "0" });
        cx.notify();
    }

    fn toggle_auto_update_check(&mut self, cx: &mut Context<Self>) {
        let next = !self.auto_update_check;
        self.auto_update_check = next;
        let _ = self
            .engine
            .store()
            .set_meta(updater::META_AUTO_UPDATE_CHECK, if next { "1" } else { "0" });
        cx.notify();
    }

    fn check_for_updates(&mut self, cx: &mut Context<Self>) {
        let now = skriv_sync::now_ms().to_string();
        let _ = self
            .engine
            .store()
            .set_meta(updater::META_LAST_UPDATE_CHECK_MS, &now);
        self.updater.update(cx, |u, cx| u.check(cx));
    }

    fn open_update_release_page(&self, cx: &mut Context<Self>) {
        let url = self
            .updater
            .read(cx)
            .available()
            .and_then(|r| r.release_url.clone())
            .unwrap_or_else(|| updater::RELEASES_URL.to_string());
        cx.open_url(&url);
    }

    fn trigger_update_action(&mut self, cx: &mut Context<Self>) {
        let status = self.updater.read(cx).status().clone();
        if updater::requires_manual_download(&status) {
            self.open_update_release_page(cx);
            return;
        }
        match status {
            UpdateStatus::Available(_) => {
                if updater::can_self_update() {
                    self.dismissed_update_ver = None;
                    self.updater
                        .update(cx, |u, cx| u.download_and_install(cx));
                } else {
                    self.open_update_release_page(cx);
                }
            }
            UpdateStatus::Downloading { .. } => {
                self.updater.update(cx, |u, cx| u.cancel(cx));
            }
            UpdateStatus::Staged(_) => {
                self.updater.update(cx, |u, cx| u.restart(cx));
            }
            UpdateStatus::Checking | UpdateStatus::Installing => {}
            _ => {
                self.check_for_updates(cx);
            }
        }
    }

    fn effective_update_status(&self, cx: &Context<Self>) -> UpdateStatus {
        if let Some(ref v) = self.demo_update_ver {
            if let Ok(parsed) = gpui_updater::Version::parse(v) {
                return UpdateStatus::Available(parsed);
            }
        }
        self.updater.read(cx).status().clone()
    }

    fn toggle_update_popover(&mut self, cx: &mut Context<Self>) {
        let ver = match self.effective_update_status(cx) {
            UpdateStatus::Available(v) | UpdateStatus::Staged(v) => Some(v.to_string()),
            _ => self
                .updater
                .read(cx)
                .available()
                .map(|r| r.version.to_string()),
        };
        if !self.modal_stack.is_empty() {
            self.close_all_modals(None, cx);
            self.dismissed_update_ver = None;
            cx.notify();
            return;
        }
        if self.dismissed_update_ver.as_deref() == ver.as_deref() {
            self.dismissed_update_ver = None;
        } else {
            self.dismissed_update_ver = ver;
        }
        cx.notify();
    }

    fn render_update_action_button(
        &self,
        id: &'static str,
        label: &'static str,
        primary: bool,
        disabled: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let p = self.palette();
        let fh = self.focus_for(id, cx);
        let bg = if primary {
            p.accent_green
        } else {
            p.bg_surface
        };
        let border = if primary {
            p.accent_green
        } else {
            p.border_hairline
        };
        let fg = if disabled {
            p.fg_muted
        } else if primary {
            rgb(0xFFFFFF).into()
        } else {
            p.fg_primary
        };

        div()
            .id(id)
            .when(!disabled, |el| el.track_focus(&fh).cursor_pointer())
            .flex_shrink_0()
            .h(self.sp(26.))
            .px_3()
            .rounded(px(7.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(fg)
            .when(!disabled && !primary, |el| {
                el.hover(move |s| s.bg(p.bg_surface_hover).border_color(p.border_strong))
            })
            .when(!disabled && primary, |el| el.hover(|s| s.opacity(0.88)))
            .when(!disabled, |el| {
                el.focus_visible(focus_ring(p))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.trigger_update_action(cx);
                    }))
                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                        if is_activate_key(ev) {
                            this.trigger_update_action(cx);
                            cx.stop_propagation();
                        }
                    }))
            })
            .child(label)
    }

    fn check_incoming_notifications(&mut self) {
        if !self.sync_notifications_armed {
            if !self.threads.is_empty() {
                for t in &self.threads {
                    self.seen_thread_last_ms.insert(t.id, t.last_msg_ms);
                }
                self.sync_notifications_armed = true;
            }
            return;
        }

        let now_ms = skriv_sync::now_ms();
        let store = self.engine.store().clone();
        let threads_snapshot = self.threads.clone();

        for t in &threads_snapshot {
            if t.unread_count == 0 {
                notifications::clear_thread(t.id);
            }
            let prev_ms = self.seen_thread_last_ms.get(&t.id).copied().unwrap_or(0);
            if t.last_msg_ms <= prev_ms {
                continue;
            }
            self.seen_thread_last_ms.insert(t.id, t.last_msg_ms);

            if !self.notifications_enabled || t.muted || t.archived || t.unread_count == 0 {
                continue;
            }

            let viewing_now = self.window_active
                && !self.composing_new
                && self.selected_thread_id == Some(t.id);
            if viewing_now {
                notifications::clear_thread(t.id);
                let engine = self.engine.clone();
                let tid = t.id;
                let ts = t.last_msg_ms;
                self.rt.spawn(async move {
                    let _ = engine.mark_thread_read(tid, ts).await;
                });
                continue;
            }

            let Ok(recent) = store.list_messages(t.id, 1) else {
                continue;
            };
            let Some(msg) = recent.last() else {
                continue;
            };
            if !msg.incoming || self.notified_msg_ids.contains(&msg.id) {
                continue;
            }
            // Freshness guard (5 minutes): syncing an old thread after being offline
            // shouldn't blast stale desktop popups.
            if now_ms.saturating_sub(msg.timestamp_ms) > 5 * 60_000 {
                continue;
            }

            self.notified_msg_ids.insert(msg.id.clone());
            let body_preview = notification_body_for_message(msg);
            let body = if t.is_group {
                let sender_name = msg
                    .sender_name
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| self.resolve_contact_name(&msg.sender));
                format!("{sender_name}: {body_preview}")
            } else {
                body_preview
            };
            notifications::show_message(
                t.id,
                t.display_name.clone(),
                body,
                self.notif_click_tx.clone(),
            );
        }
    }

    fn focus_for(&self, key: &'static str, cx: &mut Context<Self>) -> FocusHandle {
        let mut map = self.focus_handles.borrow_mut();
        map.entry(key)
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone()
    }

    fn active_modal(&self) -> Option<ModalKind> {
        self.modal_stack.last().copied()
    }

    fn has_modal(&self) -> bool {
        !self.modal_stack.is_empty()
    }

    fn can_go_back_modal(&self) -> bool {
        self.modal_stack.len() > 1
    }

    fn dismiss_popovers(&mut self) -> bool {
        let mut changed = false;
        if self.msg_menu_id.is_some() {
            self.msg_menu_id = None;
            self.msg_menu_confirm_delete = false;
            changed = true;
        }
        if self.thread_menu_id.is_some() {
            self.thread_menu_id = None;
            self.thread_menu_confirm_delete = false;
            changed = true;
        }
        if self.thread_info_open {
            self.thread_info_open = false;
            changed = true;
        }
        if self.hdr_actions_open {
            self.hdr_actions_open = false;
            self.confirm_delete_thread = false;
            changed = true;
        }
        changed
    }

    fn focus_active_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_modal() {
            Some(ModalKind::QuickSwitcher) => {
                self.quick_jump_input
                    .update(cx, |st, cx| st.focus(window, cx));
            }
            Some(ModalKind::PairSettings) => {
                if self.engine.is_paired() {
                    let fh = self.focus_for("modal-close", cx);
                    fh.focus(window, cx);
                } else {
                    self.ticket_input.update(cx, |st, cx| st.focus(window, cx));
                }
            }
            Some(ModalKind::Shortcuts) => {
                let key = if self.can_go_back_modal() {
                    "modal-back"
                } else {
                    "modal-close"
                };
                let fh = self.focus_for(key, cx);
                fh.focus(window, cx);
            }
            None => {
                if self.composing_new {
                    self.new_recipient_input
                        .update(cx, |st, cx| st.focus(window, cx));
                } else if self.selected_thread_id.is_some() {
                    self.composer_input
                        .update(cx, |st, cx| st.focus(window, cx));
                } else {
                    self.focus_handle.focus(window, cx);
                }
            }
        }
    }

    fn open_modal(&mut self, kind: ModalKind, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_popovers();
        self.modal_stack.clear();
        self.modal_stack.push(kind);
        self.prepare_modal_entry(kind, window, cx);
        cx.notify();
    }

    fn push_modal(&mut self, kind: ModalKind, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_popovers();
        if self.active_modal() != Some(kind) {
            self.modal_stack.push(kind);
        }
        self.prepare_modal_entry(kind, window, cx);
        cx.notify();
    }

    fn prepare_modal_entry(
        &mut self,
        kind: ModalKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            ModalKind::PairSettings => {
                self.confirm_unpair = false;
                self.refresh_desktop_qr(cx);
            }
            ModalKind::QuickSwitcher => {
                self.quick_jump_idx = 0;
                self.quick_jump_input
                    .update(cx, |st, cx| st.set_value("", window, cx));
            }
            ModalKind::Shortcuts => {}
        }
        self.focus_active_modal(window, cx);
    }

    fn pop_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_stack.pop();
        self.confirm_unpair = false;
        self.focus_active_modal(window, cx);
        cx.notify();
    }

    fn close_all_modals(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.modal_stack.clear();
        self.confirm_unpair = false;
        if let Some(w) = window {
            self.focus_active_modal(w, cx);
        }
        cx.notify();
    }

    fn open_settings_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_modal(ModalKind::PairSettings, window, cx);
    }

    fn open_shortcuts_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_modal(ModalKind::Shortcuts, window, cx);
    }

    fn step_focus_within(
        scope: &FocusHandle,
        reverse: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mut visited = Vec::new();
        for _ in 0..128 {
            if reverse {
                window.focus_prev(cx);
            } else {
                window.focus_next(cx);
            }
            if scope.contains_focused(window, cx) && !scope.is_focused(window) {
                return;
            }
            let cur = window.focused(cx);
            if visited.contains(&cur) {
                break;
            }
            visited.push(cur);
        }
        scope.focus(window, cx);
    }

    fn sp(&self, base: f32) -> Pixels {
        px((base * self.ui_scale).round())
    }

    fn set_ui_scale(
        &mut self,
        scale: f32,
        show_toast: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clamped = theme::clamp_scale(scale);
        let pct = (clamped * 100.0).round() as i32;
        if (clamped - self.ui_scale).abs() < 0.001 {
            if show_toast {
                self.set_notice_for(
                    tr_fmt("Zoom · {}%", &[&pct]),
                    std::time::Duration::from_millis(1200),
                    cx,
                );
            }
            return;
        }
        self.ui_scale = clamped;
        let _ = self
            .engine
            .store()
            .set_meta("ui_scale", &format!("{clamped:.2}"));
        theme::apply_scale(clamped, window, cx);
        self.check_timeline_resize = true;
        if show_toast {
            self.set_notice_for(
                tr_fmt("Zoom · {}%", &[&pct]),
                std::time::Duration::from_millis(1200),
                cx,
            );
        }
        cx.notify();
    }

    fn adjust_ui_scale(
        &mut self,
        delta: f32,
        show_toast: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_ui_scale(self.ui_scale + delta, show_toast, window, cx);
    }

    /// Bottom-anchors the message timeline when the composer grows or shrinks (multiline typing,
    /// pasted/staged draft images, zoom, or window resize) so the latest messages shift upward
    /// smoothly instead of getting covered behind the composer or triggering "Jump to latest".
    fn sync_timeline_resize(&mut self) -> bool {
        if self.composing_new {
            self.last_timeline_h = None;
            self.last_timeline_thread = None;
            return false;
        }
        let cur_thread = self.selected_thread_id;
        let cur_h = f32::from(self.messages_scroll.bounds().size.height);
        if cur_h <= 10.0 {
            return false;
        }
        if self.last_timeline_thread != cur_thread {
            self.last_timeline_thread = cur_thread;
            self.last_timeline_h = Some(cur_h);
            return false;
        }
        let Some(prev_h) = self.last_timeline_h else {
            self.last_timeline_h = Some(cur_h);
            return false;
        };
        let delta_h = prev_h - cur_h;
        self.last_timeline_h = Some(cur_h);
        if delta_h.abs() <= 0.5 || self.history_has_newer {
            return false;
        }
        let cur = self.messages_scroll.offset();
        let max_y = f32::from(self.messages_scroll.max_offset().y);
        let next_y = (f32::from(cur.y) - delta_h).clamp(-max_y, 0.0);
        if (next_y - f32::from(cur.y)).abs() > 0.5 {
            self.messages_scroll.set_offset(point(cur.x, px(next_y)));
            return true;
        }
        false
    }

    fn set_theme_preference(
        &mut self,
        pref: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.theme_pref = pref;
        let _ = self.engine.store().set_meta("theme_mode", pref.as_meta());
        let resolved = pref.resolve_dark(window.appearance());
        self.dark_mode = resolved;
        theme::apply_mode(resolved, Some(window), cx);
        cx.notify();
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_theme_preference(self.theme_pref.next(), window, cx);
    }

    fn is_near_bottom(&self) -> bool {
        let max_y = self.messages_scroll.max_offset().y;
        let dist = max_y + self.messages_scroll.offset().y;
        max_y <= px(40.0) || dist <= px(90.0)
    }

    fn request_scroll_to_bottom(&mut self) {
        self.pending_scroll_bottom = true;
        let max_y = self.messages_scroll.max_offset().y;
        let cur_x = self.messages_scroll.offset().x;
        self.messages_scroll.set_offset(point(cur_x, -max_y));
        self.messages_scroll.scroll_to_bottom();
    }

    fn visible_threads(&self) -> Vec<ThreadSummary> {
        self.threads
            .iter()
            .filter(|t| match self.filter {
                SidebarFilter::All => !t.archived,
                SidebarFilter::Unread => !t.archived && t.unread_count > 0,
                SidebarFilter::Archived => t.archived,
            })
            .cloned()
            .collect()
    }

    fn cycle_thread(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.visible_threads();
        if list.is_empty() {
            return;
        }
        let cur_idx = self
            .selected_thread_id
            .and_then(|id| list.iter().position(|t| t.id == id));
        let next_idx = match cur_idx {
            Some(i) => (i as isize + delta).clamp(0, (list.len() - 1) as isize) as usize,
            None => 0,
        };
        let next_id = list[next_idx].id;
        if self.selected_thread_id != Some(next_id) {
            self.select_thread(next_id, Some(window), cx);
        }
    }

    fn open_quick_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_modal(ModalKind::QuickSwitcher, window, cx);
    }

    fn open_new_message_pane(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_popovers();
        self.modal_stack.clear();
        self.thread_find_open = false;
        self.composing_new = true;
        self.new_recipients.clear();
        self.new_contact_idx = 0;
        self.new_recipient_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
            st.focus(window, cx);
        });
        self.new_msg_input.update(cx, |st, cx| {
            st.set_value("", window, cx);
        });
        cx.notify();
    }

    fn matching_compose_contacts(&self, cx: &Context<Self>) -> Vec<Contact> {
        let q = self
            .new_recipient_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        self.contacts
            .iter()
            .filter(|c| {
                q.is_empty()
                    || c.name.to_lowercase().contains(&q)
                    || c.phone_display.to_lowercase().contains(&q)
                    || c.phone_normalized.contains(&q)
            })
            .take(40)
            .cloned()
            .collect()
    }

    fn open_thread_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composing_new || self.selected_thread_id.is_none() {
            // No open conversation to search inside -> open global Ctrl+K instead
            self.open_quick_switcher(window, cx);
            return;
        }
        self.dismiss_popovers();
        self.modal_stack.clear();
        self.highlight_query = None;
        self.thread_find_open = true;
        self.thread_find_input.update(cx, |st, cx| {
            st.focus(window, cx);
        });
        self.refresh_thread_find(true, Some(window), cx);
        cx.notify();
    }

    fn close_thread_find(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.thread_find_open = false;
        self.thread_find_hits.clear();
        self.thread_find_idx = 0;
        self.highlighted_msg_id = None;
        if let Some(w) = window {
            self.thread_find_input
                .update(cx, |st, cx| st.set_value("", w, cx));
            self.composer_input.update(cx, |st, cx| st.focus(w, cx));
        }
        cx.notify();
    }

    fn refresh_thread_find(
        &mut self,
        jump_to_latest_hit: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(tid) = self.selected_thread_id else {
            self.thread_find_hits.clear();
            self.thread_find_idx = 0;
            cx.notify();
            return;
        };
        let q = self.thread_find_input.read(cx).value().trim().to_string();
        if q.is_empty() {
            self.thread_find_hits.clear();
            self.thread_find_idx = 0;
            self.highlighted_msg_id = None;
            cx.notify();
            return;
        }
        let hits = self
            .engine
            .store()
            .search_messages_in_thread(tid, &q, 500)
            .unwrap_or_default();
        self.thread_find_hits = hits;
        if self.thread_find_hits.is_empty() {
            self.thread_find_idx = 0;
            self.highlighted_msg_id = None;
            cx.notify();
            return;
        }
        if jump_to_latest_hit || self.thread_find_idx >= self.thread_find_hits.len() {
            // Land on the most recent match in the conversation first
            self.thread_find_idx = self.thread_find_hits.len() - 1;
        }
        let hit = self.thread_find_hits[self.thread_find_idx].clone();
        self.select_message_hit(hit.thread_id, hit.msg_id, false, window, cx);
    }

    fn step_thread_find(
        &mut self,
        delta: isize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let len = self.thread_find_hits.len();
        if len == 0 {
            return;
        }
        let next = ((self.thread_find_idx as isize + delta).rem_euclid(len as isize)) as usize;
        self.thread_find_idx = next;
        let hit = self.thread_find_hits[next].clone();
        self.select_message_hit(hit.thread_id, hit.msg_id, false, window, cx);
    }

    fn build_quick_jump_items(&self, cx: &Context<Self>) -> Vec<QuickJumpItem> {
        let q = self.quick_jump_input.read(cx).value().trim().to_lowercase();
        let mut cmd_title_hits = Vec::new();
        let mut cmd_sub_hits = Vec::new();
        let mut conv_hits = Vec::new();
        let mut msg_hits = Vec::new();

        // Built-in commands (title matches take top priority when searching!)
        let cmds: [(&str, &str, &str, QuickJumpAction); 7] = [
            (
                tr_text("New message"),
                tr_text("Compose a 1:1 SMS or Group MMS"),
                K_NEW_MSG,
                QuickJumpAction::NewMessage,
            ),
            (
                tr_text("Settings"),
                tr_text("Phone sync, Local / Direct mode, appearance & text size"),
                tr_text("Settings"),
                QuickJumpAction::OpenSync,
            ),
            (
                tr_text("Resync messages"),
                tr_text("Refresh conversations & messages from phone"),
                K_RESYNC,
                QuickJumpAction::Resync,
            ),
            (
                tr_text("Dark theme"),
                tr_text("Appearance · Switch to Dark mode"),
                if self.theme_pref == ThemePreference::Dark {
                    tr_text("Active")
                } else {
                    tr_text("Theme")
                },
                QuickJumpAction::SetTheme(ThemePreference::Dark),
            ),
            (
                tr_text("Light theme"),
                tr_text("Appearance · Switch to Light mode"),
                if self.theme_pref == ThemePreference::Light {
                    tr_text("Active")
                } else {
                    tr_text("Theme")
                },
                QuickJumpAction::SetTheme(ThemePreference::Light),
            ),
            (
                tr_text("System theme"),
                tr_text("Appearance · Follow OS dark/light mode"),
                if self.theme_pref == ThemePreference::System {
                    tr_text("Active")
                } else {
                    tr_text("Theme")
                },
                QuickJumpAction::SetTheme(ThemePreference::System),
            ),
            (
                tr_text("Keyboard shortcuts"),
                tr_text("View all keyboard shortcuts"),
                K_SHORTCUTS,
                QuickJumpAction::OpenShortcuts,
            ),
        ];
        let q_len = q.chars().count();
        for (title, sub, hint, action) in cmds {
            let title_lower = title.to_lowercase();
            let sub_lower = sub.to_lowercase();
            let item = QuickJumpItem {
                category: tr_text("Commands"),
                title: title.to_string(),
                subtitle: sub.to_string(),
                meta: Some(hint.to_string()),
                action,
            };
            if q.is_empty() {
                cmd_sub_hits.push(item);
            } else if q_len >= 3 {
                // Only promote a command above conversations/messages when the user has typed
                // a clear prefix (>= 3 chars and at least half of a word in the command title,
                // e.g. "sett", "dark", "theme", "new", "resy", "short").
                let strong_title_match = title_lower.starts_with(&q)
                    || title_lower.split_whitespace().any(|w| {
                        let w_len = w.chars().count();
                        w.starts_with(&q) && (q_len * 2 >= w_len)
                    });
                let sub_word_prefix = sub_lower
                    .split(|c: char| !c.is_alphanumeric())
                    .any(|w| {
                        let w_len = w.chars().count();
                        !w.is_empty() && w.starts_with(&q) && (q_len * 2 >= w_len)
                    });
                if strong_title_match {
                    cmd_title_hits.push(item);
                } else if sub_word_prefix {
                    cmd_sub_hits.push(item);
                }
            }
        }

        // Matching conversations (by contact/group name or phone number — message text hits
        // belong exclusively under Messages so hitting Enter always jumps & highlights!)
        for t in &self.threads {
            if t.archived && q.is_empty() {
                continue;
            }
            let hay_title = t.display_name.to_lowercase();
            let hay_rcpts = t.recipients.join(" ").to_lowercase();
            if q.is_empty() || hay_title.contains(&q) || hay_rcpts.contains(&q) {
                conv_hits.push(QuickJumpItem {
                    category: tr_text("Conversations"),
                    title: t.display_name.clone(),
                    subtitle: if t.snippet.is_empty() {
                        t.recipients.join(", ")
                    } else {
                        t.snippet.clone()
                    },
                    meta: if t.archived {
                        Some(tr_text("Archived").into())
                    } else {
                        Some(format_short_time(t.last_msg_ms))
                    },
                    action: QuickJumpAction::Thread(t.id),
                });
                if conv_hits.len() >= 10 {
                    break;
                }
            }
        }

        // Message content hits across all threads when typing >= 2 chars
        if q.len() >= 2 {
            if let Ok(hits) = self.engine.store().search_messages(&q, 60) {
                for hit in hits {
                    msg_hits.push(QuickJumpItem {
                        category: tr_text("Messages"),
                        title: hit.thread_title,
                        subtitle: hit.body,
                        meta: Some(format_short_time(hit.timestamp_ms)),
                        action: QuickJumpAction::Message {
                            thread_id: hit.thread_id,
                            msg_id: hit.msg_id,
                        },
                    });
                }
            }
        }

        let mut items = Vec::with_capacity(
            cmd_title_hits.len() + conv_hits.len() + msg_hits.len() + cmd_sub_hits.len(),
        );
        if q.is_empty() {
            items.extend(conv_hits);
            items.extend(cmd_sub_hits);
        } else {
            // Matching command titles (e.g. "Settings", "Dark", "Theme", "New message", "Resync")
            // always surface at the very top above message body hits.
            items.extend(cmd_title_hits);
            items.extend(conv_hits);
            items.extend(msg_hits);
            items.extend(cmd_sub_hits);
        }
        items
    }

    fn activate_quick_jump_item(
        &mut self,
        action: QuickJumpAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.modal_stack.clear();
        match action {
            QuickJumpAction::Thread(tid) => {
                self.composing_new = false;
                self.select_thread(tid, Some(window), cx);
            }
            QuickJumpAction::Message { thread_id, msg_id } => {
                let qj_q = self.quick_jump_input.read(cx).value().trim().to_string();
                self.composing_new = false;
                self.select_message_hit(thread_id, msg_id, true, Some(window), cx);
                self.highlight_query = (!qj_q.is_empty()).then_some(qj_q);
                self.schedule_highlight_fade(cx);
            }
            QuickJumpAction::NewMessage => {
                self.open_new_message_pane(window, cx);
            }
            QuickJumpAction::SetTheme(pref) => {
                self.set_theme_preference(pref, window, cx);
            }
            QuickJumpAction::Resync => {
                self.trigger_resync(cx);
            }
            QuickJumpAction::OpenSync => {
                self.open_settings_modal(window, cx);
            }
            QuickJumpAction::OpenShortcuts => {
                self.open_shortcuts_modal(window, cx);
            }
        }
    }

    fn activate_quick_jump_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.build_quick_jump_items(cx);
        if items.is_empty() {
            return;
        }
        let idx = self.quick_jump_idx.min(items.len() - 1);
        let action = items[idx].action.clone();
        self.activate_quick_jump_item(action, window, cx);
    }

    /// Maps logical quick-jump item index to its child index inside `qj-scroll` (accounting for section headers).
    fn quick_jump_child_index(items: &[QuickJumpItem], target_idx: usize) -> usize {
        let mut child_idx = 0usize;
        let mut last_cat = "";
        for (i, item) in items.iter().enumerate() {
            if item.category != last_cat {
                last_cat = item.category;
                child_idx += 1;
            }
            if i == target_idx {
                return child_idx;
            }
            child_idx += 1;
        }
        child_idx
    }

    fn compute_message_child_target(&self, target_msg_id: &str) -> Option<(usize, String)> {
        // Child 0 is the top breathing spacer; each day change inserts 1 date-divider child.
        // ScrollbarLayer is appended AFTER all message children so indices match 1-to-1.
        let folded = fold_reactions(&self.messages);
        let mut child_idx = 1usize;
        let mut prev_day = String::new();
        for item in &folded {
            let day = format_date_header(item.message.timestamp_ms);
            if day != prev_day {
                prev_day = day;
                child_idx += 1;
            }
            if item.message.id == target_msg_id {
                return Some((child_idx, item.message.id.clone()));
            }
            child_idx += 1;
        }
        // Fallback: if the matched message was a reaction SMS folded onto an earlier bubble,
        // land on and highlight the nearest preceding folded message by timestamp.
        let target_ts = self
            .messages
            .iter()
            .find(|m| m.id == target_msg_id)
            .map(|m| m.timestamp_ms)?;
        let mut fallback = None;
        let mut idx = 1usize;
        let mut day_acc = String::new();
        for item in &folded {
            let day = format_date_header(item.message.timestamp_ms);
            if day != day_acc {
                day_acc = day;
                idx += 1;
            }
            if item.message.timestamp_ms <= target_ts {
                fallback = Some((idx, item.message.id.clone()));
            }
            idx += 1;
        }
        fallback
    }

    fn scroll_item_to_center(&self, ix: usize) {
        let viewport = self.messages_scroll.bounds();
        if viewport.size.height > px(0.) {
            if let Some(item_bounds) = self.messages_scroll.bounds_for_item(ix) {
                let viewport_center_y = viewport.top() + viewport.size.height * 0.5;
                let item_center_y = item_bounds.top() + item_bounds.size.height * 0.5;
                let max_y = self.messages_scroll.max_offset().y;
                let desired_y = (viewport_center_y - item_center_y)
                    .min(px(0.))
                    .max(-max_y);
                let cur_x = self.messages_scroll.offset().x;
                self.messages_scroll.set_offset(point(cur_x, desired_y));
                return;
            }
        }
        self.messages_scroll.scroll_to_top_of_item(ix);
    }

    fn schedule_highlight_fade(&mut self, cx: &mut Context<Self>) {
        self.highlight_fade_gen = self.highlight_fade_gen.wrapping_add(1);
        let fade_gen = self.highlight_fade_gen;
        self.highlight_alpha = 1.0;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            // Hold full amber highlight for ~1.8s so the eye locks onto the jumped-to message
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1800))
                .await;
            const STEPS: u32 = 18;
            for step in 1..=STEPS {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(32))
                    .await;
                let t = step as f32 / STEPS as f32;
                // Smooth quadratic ease-out
                let alpha = (1.0 - t) * (1.0 - t);
                let keep_going = weak
                    .update(cx, |this, cx| {
                        if this.highlight_fade_gen != fade_gen
                            || this.thread_find_open
                            || this.highlighted_msg_id.is_none()
                        {
                            return false;
                        }
                        if step == STEPS {
                            this.highlighted_msg_id = None;
                            this.highlight_query = None;
                            this.highlight_alpha = 1.0;
                        } else {
                            this.highlight_alpha = alpha;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn select_message_hit(
        &mut self,
        thread_id: i64,
        msg_id: String,
        focus_composer: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.highlight_fade_gen = self.highlight_fade_gen.wrapping_add(1);
        self.highlight_alpha = 1.0;
        self.anchored_msg_id = Some((thread_id, msg_id.clone()));
        self.highlighted_msg_id = Some(msg_id.clone());
        let same_thread = self.selected_thread_id == Some(thread_id);
        let already_loaded = same_thread && self.messages.iter().any(|m| m.id == msg_id);
        if !already_loaded {
            // Load the thread window centered around `msg_id` WITHOUT calling scroll_to_bottom()
            self.select_thread_inner(
                thread_id,
                false,
                if focus_composer { window } else { None },
                cx,
            );
        } else if focus_composer {
            if let Some(w) = window {
                self.composer_input.update(cx, |st, cx| st.focus(w, cx));
            }
        }
        self.pending_scroll_bottom = false;
        if let Some((ix, visible_msg_id)) = self.compute_message_child_target(&msg_id) {
            self.highlighted_msg_id = Some(visible_msg_id);
            self.pending_scroll_item = Some(ix);
            if already_loaded {
                self.scroll_item_to_center(ix);
            }
        }
        cx.notify();
    }

    fn handle_global_keystroke(
        &mut self,
        ks: &Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        #[cfg(target_os = "macos")]
        let primary = ks.modifiers.platform && !ks.modifiers.control;
        #[cfg(not(target_os = "macos"))]
        let primary = ks.modifiers.control;
        let key = ks.key.as_str();

        // Escape dismisses one layer at a time
        if key == "escape" {
            if self.lightbox_menu_pos.is_some() {
                self.lightbox_menu_pos = None;
                cx.notify();
                return true;
            }
            if self.lightbox_path.is_some() {
                self.lightbox_path = None;
                self.lightbox_menu_pos = None;
                cx.notify();
                return true;
            }
            if self.dismiss_popovers() {
                cx.notify();
                return true;
            }
            if self.has_modal() {
                self.pop_modal(window, cx);
                return true;
            }
            if self.thread_find_open {
                self.close_thread_find(Some(window), cx);
                return true;
            }
            if self.composing_new {
                self.composing_new = false;
                if self.selected_thread_id.is_some() {
                    self.composer_input
                        .update(cx, |st, cx| st.focus(window, cx));
                }
                cx.notify();
                return true;
            }
            if self.confirm_delete_thread {
                self.confirm_delete_thread = false;
                cx.notify();
                return true;
            }
            if self.highlighted_msg_id.is_some() {
                self.highlighted_msg_id = None;
                self.highlight_query = None;
                cx.notify();
                return true;
            }
            return false;
        }

        // Alt+Left navigates back one level inside a stacked modal (e.g. Shortcuts -> Settings)
        if ks.modifiers.alt && !primary && !ks.modifiers.shift && key == "left" && self.can_go_back_modal() {
            self.pop_modal(window, cx);
            return true;
        }

        // Global Tab / Shift+Tab accessibility navigation & modal focus trapping
        if key == "tab" && !primary && !ks.modifiers.alt {
            if self.lightbox_path.is_some() {
                // Keep focus trapped while image lightbox is open
                return true;
            }
            match self.active_modal() {
                Some(ModalKind::QuickSwitcher) => {
                    let items = self.build_quick_jump_items(cx);
                    let count = items.len();
                    if count > 0 {
                        let next = if ks.modifiers.shift {
                            self.quick_jump_idx.saturating_sub(1)
                        } else {
                            (self.quick_jump_idx + 1).min(count - 1)
                        };
                        if next != self.quick_jump_idx {
                            self.quick_jump_idx = next;
                            let child_ix = Self::quick_jump_child_index(&items, self.quick_jump_idx);
                            self.quick_jump_scroll.scroll_to_item(child_ix);
                            cx.notify();
                        }
                    }
                    return true;
                }
                Some(ModalKind::PairSettings | ModalKind::Shortcuts) => {
                    let modal_fh = self.modal_focus_handle.clone();
                    Self::step_focus_within(&modal_fh, ks.modifiers.shift, window, cx);
                    cx.notify();
                    return true;
                }
                None => {
                    if ks.modifiers.shift {
                        window.focus_prev(cx);
                    } else {
                        window.focus_next(cx);
                    }
                    cx.notify();
                    return true;
                }
            }
        }

        // Arrow / Home / End navigation when keyboard focus is on the sidebar conversation list
        if !self.has_modal()
            && self.lightbox_path.is_none()
            && !primary
            && !ks.modifiers.alt
            && !ks.modifiers.shift
        {
            let sidebar_list_focused = self
                .focus_handles
                .borrow()
                .get("sidebar-active-thread")
                .is_some_and(|fh| fh.is_focused(window));
            if sidebar_list_focused {
                match key {
                    "up" => {
                        self.cycle_thread(-1, window, cx);
                        // Keep focus on the sidebar roving list so you can arrow through threads!
                        let fh = self.focus_for("sidebar-active-thread", cx);
                        fh.focus(window, cx);
                        return true;
                    }
                    "down" => {
                        self.cycle_thread(1, window, cx);
                        let fh = self.focus_for("sidebar-active-thread", cx);
                        fh.focus(window, cx);
                        return true;
                    }
                    "home" => {
                        if let Some(first) = self.visible_threads().first() {
                            let id = first.id;
                            self.select_thread(id, None, cx);
                            let fh = self.focus_for("sidebar-active-thread", cx);
                            fh.focus(window, cx);
                        }
                        return true;
                    }
                    "end" => {
                        if let Some(last) = self.visible_threads().last() {
                            let id = last.id;
                            self.select_thread(id, None, cx);
                            let fh = self.focus_for("sidebar-active-thread", cx);
                            fh.focus(window, cx);
                        }
                        return true;
                    }
                    "enter" | "space" => {
                        self.composer_input.update(cx, |st, cx| st.focus(window, cx));
                        return true;
                    }
                    _ => {}
                }
            }
        }

        // Navigation inside Quick Switcher (Ctrl+K) — clamps at first & last item (no wrap-around)
        if self.active_modal() == Some(ModalKind::QuickSwitcher) {
            let items = self.build_quick_jump_items(cx);
            let count = items.len();
            if count > 0 {
                if key == "down" {
                    let next = (self.quick_jump_idx + 1).min(count - 1);
                    if next != self.quick_jump_idx {
                        self.quick_jump_idx = next;
                        let child_ix = Self::quick_jump_child_index(&items, self.quick_jump_idx);
                        self.quick_jump_scroll.scroll_to_item(child_ix);
                        cx.notify();
                    }
                    return true;
                }
                if key == "up" {
                    let next = self.quick_jump_idx.saturating_sub(1);
                    if next != self.quick_jump_idx {
                        self.quick_jump_idx = next;
                        let child_ix = Self::quick_jump_child_index(&items, self.quick_jump_idx);
                        self.quick_jump_scroll.scroll_to_item(child_ix);
                        cx.notify();
                    }
                    return true;
                }
            }
        }

        // Keyboard navigation inside inline New Message compose view (Ctrl+N)
        if !self.has_modal()
            && self.lightbox_path.is_none()
            && self.composing_new
            && !primary
            && !ks.modifiers.alt
        {
            let to_focused = self
                .new_recipient_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
            if to_focused {
                let matches = self.matching_compose_contacts(cx);
                let count = matches.len();
                if count > 0 && !ks.modifiers.shift && (key == "down" || key == "up") {
                    let next = if key == "down" {
                        (self.new_contact_idx + 1).min(count - 1)
                    } else {
                        self.new_contact_idx.saturating_sub(1)
                    };
                    if next != self.new_contact_idx {
                        self.new_contact_idx = next;
                        // +1 accounts for the "Contacts" header row at child index 0
                        self.new_contacts_scroll
                            .scroll_to_item(self.new_contact_idx + 1);
                        cx.notify();
                    }
                    return true;
                }
                if key == "backspace"
                    && self.new_recipient_input.read(cx).value().is_empty()
                    && !self.new_recipients.is_empty()
                {
                    self.new_recipients.pop();
                    cx.notify();
                    return true;
                }
            }
        }

        // Ctrl/Cmd+G (or F3) and Ctrl/Cmd+Shift+G (or Shift+F3): cycle in-conversation Find matches
        if !self.has_modal()
            && self.lightbox_path.is_none()
            && self.thread_find_open
            && ((primary && !ks.modifiers.alt && key.eq_ignore_ascii_case("g"))
                || (!primary && !ks.modifiers.alt && key == "f3"))
        {
            self.step_thread_find(if ks.modifiers.shift { 1 } else { -1 }, Some(window), cx);
            return true;
        }

        // Up/Down arrow navigation inside in-conversation Find bar (Ctrl+F)
        if !self.has_modal()
            && self.lightbox_path.is_none()
            && self.thread_find_open
            && !primary
            && !ks.modifiers.alt
            && !ks.modifiers.shift
            && !self.thread_find_hits.is_empty()
            && (key == "up" || key == "down")
        {
            self.step_thread_find(if key == "up" { -1 } else { 1 }, Some(window), cx);
            return true;
        }

        // Ctrl/Cmd+K or Ctrl/Cmd+P: Global Quick Switcher
        if primary && !ks.modifiers.alt && (key == "k" || key == "p") {
            if self.active_modal() == Some(ModalKind::QuickSwitcher) {
                self.close_all_modals(Some(window), cx);
            } else {
                self.open_quick_switcher(window, cx);
            }
            return true;
        }

        // Ctrl/Cmd+F: Find in current conversation (Slack / Antigravity style)
        if primary && !ks.modifiers.shift && !ks.modifiers.alt && key == "f" {
            self.open_thread_find(window, cx);
            return true;
        }

        // Ctrl/Cmd+N: Inline New Message compose view
        if primary && !ks.modifiers.shift && !ks.modifiers.alt && key == "n" {
            self.open_new_message_pane(window, cx);
            return true;
        }

        // Ctrl/Cmd + (+ / =): Zoom in (up to 150%)
        if primary && !ks.modifiers.alt && matches!(key, "=" | "+" | "add") {
            self.adjust_ui_scale(0.1, true, window, cx);
            return true;
        }

        // Ctrl/Cmd + (-): Zoom out (down to 80%)
        if primary && !ks.modifiers.alt && matches!(key, "-" | "_" | "subtract") {
            self.adjust_ui_scale(-0.1, true, window, cx);
            return true;
        }

        // Ctrl/Cmd + 0: Reset zoom to 100%
        if primary && !ks.modifiers.shift && !ks.modifiers.alt && key == "0" {
            self.set_ui_scale(1.0, true, window, cx);
            return true;
        }

        // Ctrl/Cmd+R or F5: Resync messages with phone
        if (primary && !ks.modifiers.shift && !ks.modifiers.alt && key.eq_ignore_ascii_case("r"))
            || (!primary && !ks.modifiers.shift && !ks.modifiers.alt && key == "f5")
        {
            self.trigger_resync(cx);
            return true;
        }

        // Ctrl/Cmd+Shift+L: Toggle Dark/Light mode
        if primary && ks.modifiers.shift && !ks.modifiers.alt && key.eq_ignore_ascii_case("l") {
            self.toggle_theme(window, cx);
            return true;
        }

        // Ctrl/Cmd+Shift+A: Attach media
        if primary && ks.modifiers.shift && !ks.modifiers.alt && key.eq_ignore_ascii_case("a") {
            self.pick_attachment(window, cx);
            return true;
        }

        // Ctrl+/ or F1: Shortcuts cheatsheet
        if (primary && key == "/") || key == "f1" {
            if self.active_modal() == Some(ModalKind::Shortcuts) {
                self.pop_modal(window, cx);
            } else if self.active_modal() == Some(ModalKind::PairSettings) {
                self.push_modal(ModalKind::Shortcuts, window, cx);
            } else {
                self.open_shortcuts_modal(window, cx);
            }
            return true;
        }

        // Alt+Up/Down or Ctrl+Up/Down: cycle conversations
        if (ks.modifiers.alt || primary) && !ks.modifiers.shift && !self.has_modal() {
            if key == "up" {
                self.cycle_thread(-1, window, cx);
                return true;
            }
            if key == "down" {
                self.cycle_thread(1, window, cx);
                return true;
            }
        }

        // PageUp / PageDown: scroll message list
        if !self.has_modal() && self.lightbox_path.is_none() {
            if key == "pageup" {
                let cur = self.messages_scroll.offset();
                let next_y = (cur.y + px(360.0)).min(px(0.0));
                self.messages_scroll.set_offset(point(cur.x, next_y));
                cx.notify();
                return true;
            }
            if key == "pagedown" {
                let cur = self.messages_scroll.offset();
                let max_y = self.messages_scroll.max_offset().y;
                let next_y = (cur.y - px(360.0)).max(-max_y);
                self.messages_scroll.set_offset(point(cur.x, next_y));
                cx.notify();
                return true;
            }
        }

        false
    }

    fn stage_draft_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(tid) = self.selected_thread_id else {
            return;
        };
        self.check_timeline_resize = true;
        for path in paths {
            let engine = self.engine.clone();
            self.rt.spawn(async move {
                if let Err(err) = engine.add_local_draft_attachment(tid, path).await {
                    log::warn!("stage draft attachment failed: {err:#}");
                }
            });
        }
        cx.notify();
    }

    fn ensure_draft_attachments_fetched(&mut self, atts: &[DraftAttachmentMeta]) {
        for att in atts {
            if self.draft_attachment_paths.contains_key(&att.id) {
                continue;
            }
            if let Ok(Some(p)) = self.engine.store().get_draft_attachment_path(&att.id) {
                self.draft_attachment_paths.insert(att.id.clone(), p);
                continue;
            }
            if !self.in_flight_draft_attachments.contains(&att.id)
                && matches!(self.connection, ConnectionState::Connected { .. })
            {
                self.in_flight_draft_attachments.insert(att.id.clone());
                let id = att.id.clone();
                let engine = self.engine.clone();
                self.rt.spawn(async move {
                    let _ = engine.fetch_draft_attachment(id).await;
                });
            }
        }
    }

    fn handle_composer_paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let mut to_stage = Vec::new();
        let paste_dir = self.engine.store().data_dir().join("pasted");

        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(img) => {
                    if let Ok(path) = save_clipboard_image(img, &paste_dir) {
                        to_stage.push(path);
                    }
                }
                ClipboardEntry::ExternalPaths(ext) => {
                    for p in ext.paths() {
                        if p.is_file() {
                            to_stage.push(p.clone());
                        }
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }

        if !to_stage.is_empty() {
            self.stage_draft_files(to_stage, cx);
            true
        } else {
            false
        }
    }

    fn refresh_desktop_qr(&mut self, cx: &mut Context<Self>) {
        let engine = self.engine.clone();
        let rt = self.rt.clone();
        let dev_name = self.device_name_input.read(cx).value().trim().to_string();
        let data_dir = self.engine.store().data_dir().to_path_buf();
        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move {
                    let ticket = engine.begin_qr_pairing(dev_name, 300).await?;
                    render_qr_png(&ticket, &data_dir)
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if let Ok(Ok(path)) = res {
                    this.qr_code_path = Some(path);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn set_notice(&mut self, msg: String, cx: &mut Context<Self>) {
        self.set_notice_for(msg, std::time::Duration::from_secs(4), cx);
    }

    fn set_notice_for(&mut self, msg: String, duration: std::time::Duration, cx: &mut Context<Self>) {
        self.notice_gen = self.notice_gen.wrapping_add(1);
        let token = self.notice_gen;
        self.banner_message = Some((msg, false));
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(duration).await;
            let _ = weak.update(cx, |this, cx| {
                if this.notice_gen == token && matches!(this.banner_message, Some((_, false))) {
                    this.banner_message = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn trigger_resync(&mut self, cx: &mut Context<Self>) {
        if !self.engine.is_paired() {
            return;
        }
        let engine = self.engine.clone();
        self.rt.spawn(async move {
            let _ = engine.request_full_resync().await;
        });
        self.set_notice(tr_text("Resyncing with phone…").to_string(), cx);
    }

    fn handle_engine_event(&mut self, ev: DesktopEvent, cx: &mut Context<Self>) {
        match ev {
            DesktopEvent::ConnectionChanged(state) => {
                if std::env::var("SKRIV_DEMO").ok().as_deref() == Some("1") {
                    return;
                }
                let was_unpaired = matches!(self.connection, ConnectionState::Unpaired);
                self.connection = state;
                if matches!(self.connection, ConnectionState::Connected { .. }) {
                    self.pairing_busy = false;
                    // Only auto-dismiss Settings when completing initial pairing; never interrupt
                    // an already-paired user inspecting Settings or clicking Resync!
                    if was_unpaired && self.active_modal() == Some(ModalKind::PairSettings) {
                        self.modal_stack.clear();
                    }
                }
            }
            DesktopEvent::DataChanged => {
                let near = self.is_near_bottom();
                let prev_last_id = self.messages.last().map(|m| m.id.clone());
                let prev_outbox_len = self.outbox.len();
                self.reload_from_store(false, cx);
                self.check_incoming_notifications();
                let new_last_id = self.messages.last().map(|m| m.id.clone());
                if near && (new_last_id != prev_last_id || self.outbox.len() > prev_outbox_len) {
                    self.request_scroll_to_bottom();
                }
            }
            DesktopEvent::PhoneStatusUpdated(st) => {
                self.phone_status = Some(st);
            }
            DesktopEvent::AttachmentReady { part_id, path } => {
                let near = self.is_near_bottom();
                self.in_flight_attachments.remove(&part_id);
                self.cache_image_dims(&path);
                let final_path = if let Some((fname, mime)) =
                    self.pending_open_attachments.remove(&part_id)
                {
                    let resolved = self
                        .engine
                        .store()
                        .ensure_attachment_extension(&part_id, fname.as_deref(), &mime)
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| path.clone());
                    if let Err(err) = open_file_with_os(&resolved) {
                        self.banner_message =
                            Some((tr_fmt("Could not open file: {}", &[&err]), true));
                    }
                    resolved
                } else {
                    path
                };
                self.cached_attachments.insert(part_id, final_path);
                if near {
                    self.request_scroll_to_bottom();
                }
            }
            DesktopEvent::DraftUpdated {
                thread_id,
                text,
                attachments,
            } => {
                if text.is_empty() {
                    self.drafts.remove(&thread_id);
                } else {
                    self.drafts.insert(thread_id, text.clone());
                }
                if attachments.is_empty() {
                    self.draft_attachments.remove(&thread_id);
                } else {
                    self.ensure_draft_attachments_fetched(&attachments);
                    self.draft_attachments.insert(thread_id, attachments);
                }
                if self.selected_thread_id == Some(thread_id) {
                    self.check_timeline_resize = true;
                    let cur = self.composer_input.read(cx).value().to_string();
                    if cur != text {
                        self.pending_composer_draft = Some(text);
                    }
                }
            }
            DesktopEvent::DraftAttachmentReady { id, path } => {
                self.in_flight_draft_attachments.remove(&id);
                self.cache_image_dims(&path);
                self.draft_attachment_paths.insert(id, path);
            }
            DesktopEvent::Notice(msg) => {
                self.set_notice(msg, cx);
            }
            DesktopEvent::Error(msg) => {
                self.banner_message = Some((msg, true));
                self.pairing_busy = false;
            }
        }
        cx.notify();
    }

    fn cache_image_dims(&mut self, path: &Path) {
        if self.image_dims.contains_key(path) {
            return;
        }
        if let Ok((w, h)) = image::image_dimensions(path) {
            if w > 0 && h > 0 {
                self.image_dims
                    .insert(path.to_path_buf(), (w as f32, h as f32));
            }
        }
    }

    fn reload_from_store(&mut self, scroll_bottom: bool, cx: &mut Context<Self>) {
        let store = self.engine.store().clone();
        self.threads = store.list_threads().unwrap_or_default();
        self.contacts = store.list_contacts().unwrap_or_default();
        self.outbox = store.list_all_outbox().unwrap_or_default();
        let outbox_paths: Vec<PathBuf> = self
            .outbox
            .iter()
            .flat_map(|o| o.attachment_paths.iter().map(PathBuf::from))
            .collect();
        for p in outbox_paths {
            self.cache_image_dims(&p);
        }
        self.drafts.clear();
        self.draft_attachments.clear();
        if let Ok(all) = store.list_all_drafts() {
            for (tid, (txt, atts)) in all {
                if !txt.is_empty() {
                    self.drafts.insert(tid, txt);
                }
                if !atts.is_empty() {
                    self.ensure_draft_attachments_fetched(&atts);
                    self.draft_attachments.insert(tid, atts);
                }
            }
        }
        if self.phone_status.is_none() {
            self.phone_status = store.load_phone_status().ok().flatten();
        }
        let had_selection = self.selected_thread_id.is_some();
        if self.selected_thread_id.is_none() {
            self.selected_thread_id = self
                .threads
                .iter()
                .find(|t| !t.archived)
                .or_else(|| self.threads.first())
                .map(|t| t.id);
        }
        if let Some(tid) = self.selected_thread_id {
            if let Some((anchor_tid, ref anchor_mid)) = self.anchored_msg_id {
                if anchor_tid == tid {
                    let (msgs, has_newer) = store
                        .list_messages_around(tid, anchor_mid, 50, 300)
                        .unwrap_or_default();
                    self.messages = msgs;
                    self.history_has_newer = has_newer;
                } else {
                    self.anchored_msg_id = None;
                    self.history_has_newer = false;
                    self.messages = store.list_messages(tid, 300).unwrap_or_default();
                }
            } else {
                self.history_has_newer = false;
                self.messages = store.list_messages(tid, 300).unwrap_or_default();
            }
            let mut to_fetch = Vec::new();
            let mut newly_cached = Vec::new();
            for m in &self.messages {
                for att in &m.attachments {
                    if let Some(existing) = self.cached_attachments.get(&att.part_id).cloned() {
                        newly_cached.push(existing);
                    } else if let Ok(Some(p)) = store.get_cached_attachment(&att.part_id) {
                        newly_cached.push(p.clone());
                        self.cached_attachments.insert(att.part_id.clone(), p);
                    } else if att.mime_type.starts_with("image/")
                        && !self.in_flight_attachments.contains(&att.part_id)
                        && matches!(self.connection, ConnectionState::Connected { .. })
                    {
                        self.in_flight_attachments.insert(att.part_id.clone());
                        to_fetch.push(att.part_id.clone());
                    }
                }
            }
            for p in newly_cached {
                self.cache_image_dims(&p);
            }
            // Auto-fetch inline photos for the active thread in background
            for pid in to_fetch {
                let engine = self.engine.clone();
                self.rt.spawn(async move {
                    let _ = engine.fetch_attachment(pid).await;
                });
            }
            if scroll_bottom || (!had_selection && !self.messages.is_empty()) {
                self.request_scroll_to_bottom();
            }
        } else {
            self.messages.clear();
        }
        if self.thread_find_open {
            self.refresh_thread_find(false, None, cx);
        } else {
            cx.notify();
        }
    }

    fn select_thread(
        &mut self,
        thread_id: i64,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.composing_new = false;
        self.anchored_msg_id = None;
        self.history_has_newer = false;
        self.highlighted_msg_id = None;
        self.highlight_query = None;
        if self.selected_thread_id != Some(thread_id) {
            self.last_timeline_h = None;
            self.last_timeline_thread = None;
            self.thread_find_open = false;
            self.thread_find_hits.clear();
            self.thread_find_idx = 0;
        }
        self.select_thread_inner(thread_id, true, window, cx);
    }

    fn select_thread_inner(
        &mut self,
        thread_id: i64,
        scroll_bottom: bool,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.selected_thread_id = Some(thread_id);
        self.confirm_delete_thread = false;
        self.msg_menu_id = None;
        self.msg_menu_confirm_delete = false;
        self.thread_menu_id = None;
        self.thread_menu_confirm_delete = false;
        self.thread_info_open = false;
        self.hdr_actions_open = false;
        self.reload_from_store(scroll_bottom, cx);
        if scroll_bottom {
            self.messages_scroll.scroll_to_bottom();
        }
        if let Some(t) = self.threads.iter().find(|t| t.id == thread_id) {
            notifications::clear_thread(thread_id);
            if t.unread_count > 0 {
                let engine = self.engine.clone();
                let ts = t.last_msg_ms;
                self.rt.spawn(async move {
                    let _ = engine.mark_thread_read(thread_id, ts).await;
                });
            }
        }
        let thread_draft = self.drafts.get(&thread_id).cloned().unwrap_or_default();
        if let Some(w) = window {
            self.suppress_draft_sync = true;
            self.composer_input.update(cx, |st, cx| {
                st.set_value(&thread_draft, w, cx);
                st.focus(w, cx);
            });
            self.suppress_draft_sync = false;
        } else {
            self.pending_composer_draft = Some(thread_draft);
        }
        cx.notify();
    }

    fn send_current_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tid) = self.selected_thread_id else {
            return;
        };
        let Some(thread) = self.threads.iter().find(|t| t.id == tid).cloned() else {
            return;
        };
        let body = self.composer_input.read(cx).value().trim().to_string();
        let staged_meta = self.draft_attachments.remove(&tid).unwrap_or_default();
        let attachments: Vec<PathBuf> = staged_meta
            .iter()
            .filter_map(|a| {
                self.draft_attachment_paths
                    .get(&a.id)
                    .cloned()
                    .or_else(|| self.engine.store().get_draft_attachment_path(&a.id).ok().flatten())
            })
            .collect();
        if body.is_empty() && attachments.is_empty() {
            return;
        }
        let now_ms = skriv_sync::now_ms();
        if std::env::var("SKRIV_DEMO").ok().as_deref() == Some("1") {
            let msg = Message {
                id: format!("sms:demo-sent-{now_ms}"),
                thread_id: tid,
                client_msg_id: None,
                sender: String::new(),
                sender_name: None,
                body: body.clone(),
                timestamp_ms: now_ms,
                incoming: false,
                is_mms: false,
                status: MessageStatus::Delivered,
                error_detail: None,
                attachments: vec![],
                subscription_id: -1,
            };
            let _ = self.engine.store().clear_local_draft(tid, now_ms);
            let _ = self.engine.store().upsert_message(&msg);
            if let Some(mut t) = self.threads.iter().find(|t| t.id == tid).cloned() {
                t.snippet = body.clone();
                t.last_msg_ms = now_ms;
                t.unread_count = 0;
                let _ = self.engine.store().upsert_thread(&t);
            }
            self.suppress_draft_sync = true;
            self.composer_input
                .update(cx, |st, cx| st.set_value("", window, cx));
            self.suppress_draft_sync = false;
            self.drafts.remove(&tid);
            self.reload_from_store(false, cx);
            self.request_scroll_to_bottom();
            cx.notify();
            return;
        }
        let client_msg_id = uuid::Uuid::new_v4().to_string();
        let path_strings: Vec<String> = attachments
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();

        // Pre-cache image dimensions & synchronously clear local Loro draft + enqueue optimistic
        // outbox entry on Frame 0 so there is ZERO gap or draft-resurrection flicker.
        for p in &attachments {
            self.cache_image_dims(p);
        }
        // Invalidate any pending debounced typing sync from before this send!
        self.draft_sync_gen = self.draft_sync_gen.wrapping_add(1);
        let clear_update = self
            .engine
            .store()
            .clear_local_draft(tid, now_ms)
            .ok()
            .flatten();
        let entry = OutboxEntry {
            client_msg_id: client_msg_id.clone(),
            recipients: thread.recipients.clone(),
            body: body.clone(),
            attachment_paths: path_strings,
            subscription_id: -1,
            created_at_ms: now_ms,
            state: "queued".into(),
            error: None,
        };
        let _ = self.engine.store().enqueue_outbox(&entry);
        self.outbox.push(entry);

        // Optimistically update sidebar snippet & timestamp on Frame 0
        if let Some(t) = self.threads.iter_mut().find(|t| t.id == tid) {
            t.snippet = if !body.is_empty() {
                body.clone()
            } else {
                "Photo".to_string()
            };
            t.last_msg_ms = t.last_msg_ms.max(now_ms);
            t.unread_count = 0;
        }

        self.suppress_draft_sync = true;
        self.composer_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.suppress_draft_sync = false;
        self.drafts.remove(&tid);
        self.anchored_msg_id = None;
        self.highlighted_msg_id = None;
        if self.history_has_newer {
            self.history_has_newer = false;
            self.reload_from_store(true, cx);
        } else {
            self.request_scroll_to_bottom();
        }

        let engine = self.engine.clone();
        let recipients = thread.recipients.clone();
        let read_ts = now_ms.max(thread.last_msg_ms);
        self.rt.spawn(async move {
            let send_fut = async {
                let res = if !attachments.is_empty() || recipients.len() > 1 {
                    engine
                        .send_mms_with_id(client_msg_id, recipients, body, attachments, -1)
                        .await
                } else {
                    engine
                        .send_sms_with_id(client_msg_id, recipients, body, -1)
                        .await
                };
                if let Err(err) = res {
                    log::warn!("send failed: {err:#}");
                }
            };
            let draft_fut = async {
                if clear_update.is_some() {
                    let _ = engine.sync_thread_draft(tid).await;
                }
            };
            let read_fut = async {
                let _ = engine.mark_thread_read(tid, read_ts).await;
            };
            tokio::join!(send_fut, draft_fut, read_fut);
        });
        cx.notify();
    }

    fn pick_attachment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(tr_text("Attach image or media for MMS").to_string().into()),
        });
        let composer = self.composer_input.clone();
        cx.spawn_in(window, async move |weak, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = weak.update_in(cx, |this, window, cx| {
                    this.stage_draft_files(paths, cx);
                    composer.update(cx, |st, cx| st.focus(window, cx));
                });
            }
        })
        .detach();
    }

    fn open_attachment(&mut self, att: AttachmentMeta, cx: &mut Context<Self>) {
        let part_id = att.part_id.clone();
        let is_image = att.mime_type.starts_with("image/");
        if let Some(cached) = self.cached_attachments.get(&part_id).cloned() {
            if is_image {
                self.lightbox_path = Some(cached);
                cx.notify();
            } else {
                let path = self
                    .engine
                    .store()
                    .ensure_attachment_extension(
                        &part_id,
                        att.filename.as_deref(),
                        &att.mime_type,
                    )
                    .ok()
                    .flatten()
                    .unwrap_or(cached);
                self.cached_attachments.insert(part_id, path.clone());
                if let Err(err) = open_file_with_os(&path) {
                    self.banner_message = Some((tr_fmt("Could not open file: {}", &[&err]), true));
                    cx.notify();
                }
            }
            return;
        }
        if !matches!(self.connection, ConnectionState::Connected { .. }) {
            self.banner_message = Some((
                tr_text("Phone is offline — connect to download this file").to_string(),
                true,
            ));
            cx.notify();
            return;
        }
        if !is_image {
            self.pending_open_attachments
                .insert(part_id.clone(), (att.filename.clone(), att.mime_type.clone()));
        }
        self.in_flight_attachments.insert(part_id.clone());
        let engine = self.engine.clone();
        let weak = cx.entity().downgrade();
        let pid_err = part_id.clone();
        let rt = self.rt.clone();
        cx.spawn(async move |_, cx| {
            let res = rt
                .spawn(async move { engine.fetch_attachment(part_id).await })
                .await;
            if let Ok(Err(err)) = res {
                let _ = weak.update(cx, |this, cx| {
                    this.in_flight_attachments.remove(&pid_err);
                    this.pending_open_attachments.remove(&pid_err);
                    this.banner_message =
                        Some((
                            tr_fmt("Failed to download attachment: {}", &[&err]),
                            true,
                        ));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    fn mark_copied(&mut self, key: impl Into<String>, cx: &mut Context<Self>) {
        let key = key.into();
        self.copied_gen = self.copied_gen.wrapping_add(1);
        let my_gen = self.copied_gen;
        self.copied_key = Some(key);
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1400))
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.copied_gen == my_gen {
                    this.copied_key = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn is_copied(&self, key: &str) -> bool {
        self.copied_key.as_deref() == Some(key)
    }

    fn copy_text(&mut self, text: String, key: impl Into<String>, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.mark_copied(key, cx);
    }

    fn copy_image(&mut self, path: PathBuf, key: impl Into<String>, cx: &mut Context<Self>) {
        match load_png_bytes_for_clipboard(&path) {
            Ok(png_bytes) => {
                let image = Image::from_bytes(ImageFormat::Png, png_bytes);
                cx.write_to_clipboard(ClipboardItem::new_image(&image));
                self.mark_copied(key, cx);
            }
            Err(err) => {
                log::warn!("copy_image failed for {}: {err:#}", path.display());
                self.banner_message = Some((tr_text("Could not copy image").to_string(), true));
                cx.notify();
            }
        }
    }

    fn send_reaction(
        &mut self,
        target_body: String,
        is_media: bool,
        emoji: &str,
        already_reacted: bool,
        cx: &mut Context<Self>,
    ) {
        self.msg_menu_id = None;
        self.msg_menu_confirm_delete = false;
        // SMS does not support unsending reactions; tapping an already-sent reaction is a no-op
        // instead of deleting it only locally or spamming a "Removed ..." SMS.
        if already_reacted {
            cx.notify();
            return;
        }
        let Some(tid) = self.selected_thread_id else {
            return;
        };
        let Some(thread) = self.threads.iter().find(|t| t.id == tid).cloned() else {
            return;
        };

        let text = format_outgoing_reaction(emoji, &target_body, is_media, false);
        let now_ms = skriv_sync::now_ms();
        let client_msg_id = uuid::Uuid::new_v4().to_string();
        let entry = OutboxEntry {
            client_msg_id: client_msg_id.clone(),
            recipients: thread.recipients.clone(),
            body: text.clone(),
            attachment_paths: vec![],
            subscription_id: -1,
            created_at_ms: now_ms,
            state: "queued".into(),
            error: None,
        };
        // Enqueue synchronously on Frame 0 so the reaction chip renders immediately with zero flicker
        let _ = self.engine.store().enqueue_outbox(&entry);
        self.outbox.push(entry);

        let engine = self.engine.clone();
        let recipients = thread.recipients.clone();
        self.rt.spawn(async move {
            let res = if recipients.len() > 1 {
                engine
                    .send_mms_with_id(client_msg_id, recipients, text, vec![], -1)
                    .await
            } else {
                engine
                    .send_sms_with_id(client_msg_id, recipients, text, -1)
                    .await
            };
            if let Err(err) = res {
                log::warn!("reaction send failed: {err:#}");
            }
        });
        cx.notify();
    }

    fn delete_message(&mut self, msg_id: String, cx: &mut Context<Self>) {
        self.msg_menu_id = None;
        self.msg_menu_confirm_delete = false;
        let engine = self.engine.clone();
        self.rt.spawn(async move {
            let _ = engine.delete_message(msg_id).await;
        });
        cx.notify();
    }

    fn toggle_thread_flag(
        &mut self,
        thread_id: i64,
        pinned: Option<bool>,
        muted: Option<bool>,
        archived: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let Some(t) = self.threads.iter().find(|x| x.id == thread_id) else {
            return;
        };
        let flags = ThreadFlags {
            pinned: pinned.unwrap_or(t.pinned),
            muted: muted.unwrap_or(t.muted),
            archived: archived.unwrap_or(t.archived),
            updated_at_ms: skriv_sync::now_ms(),
        };
        let engine = self.engine.clone();
        self.rt.spawn(async move {
            let _ = engine.update_thread_flags(thread_id, flags).await;
        });
        cx.notify();
    }

    fn delete_active_thread(&mut self, cx: &mut Context<Self>) {
        let Some(tid) = self.selected_thread_id.take() else {
            return;
        };
        self.confirm_delete_thread = false;
        let engine = self.engine.clone();
        self.rt.spawn(async move {
            let _ = engine.delete_thread(tid).await;
        });
        self.reload_from_store(true, cx);
        cx.notify();
    }

    fn start_pairing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ticket = self.ticket_input.read(cx).value().trim().to_string();
        if ticket.is_empty() {
            self.banner_message = Some((
                tr_text("Paste a skriv-pair:… ticket from your Kompakt first.").to_string(),
                true,
            ));
            cx.notify();
            return;
        }
        let dev_name = self.device_name_input.read(cx).value().trim().to_string();
        self.pairing_busy = true;
        self.banner_message = Some((
            tr_text("Connecting to Mudita Kompakt over Iroh…").to_string(),
            false,
        ));
        self.ticket_input
            .update(cx, |st, cx| st.set_value("", window, cx));

        let engine = self.engine.clone();
        let rt = self.rt.clone();
        cx.spawn(async move |weak, cx| {
            let res = rt
                .spawn(async move { engine.pair(ticket, dev_name).await })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.pairing_busy = false;
                match res {
                    Ok(Ok(phone_name)) => {
                        this.modal_stack.clear();
                        this.set_notice(tr_fmt("Paired with {}", &[&phone_name]), cx);
                    }
                    Ok(Err(e)) => {
                        this.banner_message =
                            Some((tr_fmt("Pairing failed: {}", &[&format!("{e:#}")]), true));
                    }
                    Err(e) => {
                        this.banner_message =
                            Some((tr_fmt("Pairing task error: {}", &[&e]), true));
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn resolve_contact_name(&self, phone: &str) -> String {
        self.contacts
            .iter()
            .find(|c| c.phone_normalized == phone || c.phone_display == phone)
            .map(|c| c.name.clone())
            .unwrap_or_else(|| phone.to_string())
    }

    fn resolve_contact_info(&self, phone: &str) -> (Option<String>, String) {
        if let Some(c) = self
            .contacts
            .iter()
            .find(|c| c.phone_normalized == phone || c.phone_display == phone)
        {
            let disp = if !c.phone_display.trim().is_empty() {
                c.phone_display.clone()
            } else {
                format_phone_display(phone)
            };
            let name = (!c.name.trim().is_empty()).then(|| c.name.clone());
            (name, disp)
        } else {
            (None, format_phone_display(phone))
        }
    }

    fn add_typed_recipient(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let val = self.new_recipient_input.read(cx).value().trim().to_string();
        let matches = self.matching_compose_contacts(cx);

        // If the user already added recipients and hits Enter with an empty To: box (or no filter),
        // and hasn't navigated down to pick a second contact, jump straight to writing the message.
        if val.is_empty() && !self.new_recipients.is_empty() && self.new_contact_idx == 0 {
            self.new_msg_input.update(cx, |st, cx| st.focus(window, cx));
            cx.notify();
            return;
        }

        let resolved = if !matches.is_empty() {
            let idx = self.new_contact_idx.min(matches.len() - 1);
            Some(matches[idx].phone_normalized.clone())
        } else if !val.is_empty() {
            Some(val)
        } else {
            None
        };

        if let Some(phone) = resolved {
            if !self.new_recipients.contains(&phone) {
                self.new_recipients.push(phone);
            }
            self.new_recipient_input
                .update(cx, |st, cx| st.set_value("", window, cx));
            self.new_contact_idx = 0;
            // Move focus straight into the message box so typing sends immediately;
            // Shift+Tab or clicking another contact lets you add more for Group MMS.
            self.new_msg_input.update(cx, |st, cx| st.focus(window, cx));
            cx.notify();
        }
    }

    fn find_existing_thread_for_recipients(&self, rcpts: &[String]) -> Option<&ThreadSummary> {
        if rcpts.is_empty() {
            return None;
        }
        let mut target: Vec<&str> = rcpts.iter().map(|s| s.as_str()).collect();
        target.sort_unstable();
        self.threads.iter().find(|t| {
            let mut cur: Vec<&str> = t.recipients.iter().map(|s| s.as_str()).collect();
            cur.sort_unstable();
            cur == target
        })
    }

    fn resolve_or_create_thread(&mut self, rcpts: Vec<String>) -> i64 {
        if let Some(existing) = self.find_existing_thread_for_recipients(&rcpts) {
            return existing.id;
        }
        let temp_id = -(skriv_sync::now_ms() & 0x7FFF_FFFF);
        let title = rcpts
            .iter()
            .map(|r| self.resolve_contact_name(r))
            .collect::<Vec<_>>()
            .join(", ");
        let _ = self.engine.store().upsert_thread(&ThreadSummary {
            id: temp_id,
            recipients: rcpts.clone(),
            display_name: title,
            snippet: String::new(),
            last_msg_ms: skriv_sync::now_ms(),
            unread_count: 0,
            is_group: rcpts.len() > 1,
            pinned: false,
            muted: false,
            archived: false,
            read_up_to_ms: skriv_sync::now_ms(),
            updated_at_ms: skriv_sync::now_ms(),
        });
        temp_id
    }

    fn send_new_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut rcpts = self.new_recipients.clone();
        let typed = self.new_recipient_input.read(cx).value().trim().to_string();
        if !typed.is_empty() && !rcpts.contains(&typed) {
            let q = typed.to_lowercase();
            let resolved = self
                .contacts
                .iter()
                .find(|c| {
                    c.name.to_lowercase().contains(&q)
                        || c.phone_display.to_lowercase().contains(&q)
                        || c.phone_normalized.contains(&q)
                })
                .map(|c| c.phone_normalized.clone())
                .unwrap_or(typed);
            if !rcpts.contains(&resolved) {
                rcpts.push(resolved);
            }
        }
        if rcpts.is_empty() {
            self.banner_message = Some((tr_text("Add at least one recipient first").to_string(), true));
            self.new_recipient_input
                .update(cx, |st, cx| st.focus(window, cx));
            cx.notify();
            return;
        }
        let body = self.new_msg_input.read(cx).value().trim().to_string();
        if body.is_empty() {
            return;
        }
        let tid = self.resolve_or_create_thread(rcpts);
        self.new_recipients.clear();
        self.new_recipient_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.new_msg_input
            .update(cx, |st, cx| st.set_value("", window, cx));
        self.composing_new = false;
        self.select_thread(tid, Some(window), cx);
        self.suppress_draft_sync = true;
        self.composer_input
            .update(cx, |st, cx| st.set_value(&body, window, cx));
        self.suppress_draft_sync = false;
        self.send_current_draft(window, cx);
    }

    fn load_demo_data(&mut self, cx: &mut Context<Self>) {
        let store = self.engine.store();
        let now = skriv_sync::now_ms();
        let _ = store.replace_contacts(&[
            Contact {
                phone_normalized: "+15551112222".into(),
                phone_display: "(555) 111-2222".into(),
                name: "Maya Lin".into(),
                lookup_key: "c1".into(),
            },
            Contact {
                phone_normalized: "+15553334444".into(),
                phone_display: "(555) 333-4444".into(),
                name: "Sam Chen".into(),
                lookup_key: "c2".into(),
            },
            Contact {
                phone_normalized: "+15557778888".into(),
                phone_display: "(555) 777-8888".into(),
                name: "Jordan Patel".into(),
                lookup_key: "c3".into(),
            },
            Contact {
                phone_normalized: "+15559990000".into(),
                phone_display: "(555) 999-0000".into(),
                name: "Alex Rivera".into(),
                lookup_key: "c4".into(),
            },
        ]);
        let _ = store.upsert_thread(&ThreadSummary {
            id: 101,
            recipients: vec!["+15551112222".into()],
            display_name: "Maya Lin".into(),
            snippet: "Trailhead is clear, bringing coffee".into(),
            last_msg_ms: now - 120_000,
            unread_count: 2,
            is_group: false,
            pinned: true,
            muted: false,
            archived: false,
            read_up_to_ms: now - 900_000,
            updated_at_ms: now,
        });
        let _ = store.upsert_thread(&ThreadSummary {
            id: 102,
            recipients: vec!["+15553334444".into(), "+15557778888".into()],
            display_name: "Cabin Weekend".into(),
            snippet: "Sam: Grabbed firewood on the way up".into(),
            last_msg_ms: now - 3_600_000,
            unread_count: 0,
            is_group: true,
            pinned: false,
            muted: false,
            archived: false,
            read_up_to_ms: now,
            updated_at_ms: now,
        });
        let _ = store.upsert_thread(&ThreadSummary {
            id: 103,
            recipients: vec!["+15559990000".into()],
            display_name: "Alex Rivera".into(),
            snippet: "Got it, thanks!".into(),
            last_msg_ms: now - 86_400_000,
            unread_count: 0,
            is_group: false,
            pinned: false,
            muted: false,
            archived: false,
            read_up_to_ms: now,
            updated_at_ms: now,
        });
        let _ = store.upsert_message(&Message {
            id: "sms:demo1".into(),
            thread_id: 101,
            client_msg_id: None,
            sender: "+15551112222".into(),
            sender_name: Some("Maya Lin".into()),
            body: "Are we still on for 7am tomorrow?".into(),
            timestamp_ms: now - 600_000,
            incoming: true,
            is_mms: false,
            status: MessageStatus::Received,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "sms:demo2".into(),
            thread_id: 101,
            client_msg_id: None,
            sender: String::new(),
            sender_name: None,
            body: "Yes! Packing the thermos and Kompakt now.".into(),
            timestamp_ms: now - 300_000,
            incoming: false,
            is_mms: false,
            status: MessageStatus::Delivered,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "sms:demo2b".into(),
            thread_id: 101,
            client_msg_id: None,
            sender: String::new(),
            sender_name: None,
            body: "Grabbed extra mugs too — see you at the gate.".into(),
            timestamp_ms: now - 270_000,
            incoming: false,
            is_mms: false,
            status: MessageStatus::Delivered,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "sms:demo3".into(),
            thread_id: 101,
            client_msg_id: None,
            sender: "+15551112222".into(),
            sender_name: Some("Maya Lin".into()),
            body: "Trailhead is clear, bringing coffee".into(),
            timestamp_ms: now - 120_000,
            incoming: true,
            is_mms: false,
            status: MessageStatus::Received,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "sms:demo3r".into(),
            thread_id: 101,
            client_msg_id: None,
            sender: String::new(),
            sender_name: None,
            body: "Liked \"Trailhead is clear, bringing coffee\"".into(),
            timestamp_ms: now - 110_000,
            incoming: false,
            is_mms: false,
            status: MessageStatus::Delivered,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "sms:demo2r".into(),
            thread_id: 101,
            client_msg_id: None,
            sender: "+15551112222".into(),
            sender_name: Some("Maya Lin".into()),
            body: "Loved \"Grabbed extra mugs too — see you at the gate.\"".into(),
            timestamp_ms: now - 250_000,
            incoming: true,
            is_mms: false,
            status: MessageStatus::Received,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "mms:demo4".into(),
            thread_id: 102,
            client_msg_id: None,
            sender: "+15553334444".into(),
            sender_name: Some("Sam Chen".into()),
            body: "Grabbed firewood on the way up".into(),
            timestamp_ms: now - 3_600_000,
            incoming: true,
            is_mms: true,
            status: MessageStatus::Received,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "mms:demo4r".into(),
            thread_id: 102,
            client_msg_id: None,
            sender: "+15557778888".into(),
            sender_name: Some("Jordan Patel".into()),
            body: "Loved \"Grabbed firewood on the way up\"".into(),
            timestamp_ms: now - 3_500_000,
            incoming: true,
            is_mms: true,
            status: MessageStatus::Received,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "sms:demo5".into(),
            thread_id: 102,
            client_msg_id: None,
            sender: "+15557778888".into(),
            sender_name: Some("Jordan Patel".into()),
            body: "Awesome — see you both around 6!".into(),
            timestamp_ms: now - 3_300_000,
            incoming: true,
            is_mms: true,
            status: MessageStatus::Received,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        let _ = store.upsert_message(&Message {
            id: "sms:demo6".into(),
            thread_id: 103,
            client_msg_id: None,
            sender: "+15559990000".into(),
            sender_name: Some("Alex Rivera".into()),
            body: "Got it, thanks!".into(),
            timestamp_ms: now - 86_400_000,
            incoming: true,
            is_mms: false,
            status: MessageStatus::Received,
            error_detail: None,
            attachments: vec![],
            subscription_id: -1,
        });
        self.selected_thread_id = Some(101);
        self.reload_from_store(true, cx);
        cx.notify();
    }

    // --- Rendering ---

    fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let direct_only = self.direct_only;
        let (dot_color, status_label, status_tip) = match &self.connection {
            ConnectionState::Unpaired => (
                p.fg_muted,
                tr_text("Unpaired").to_string(),
                tr_text("Pair your Mudita Kompakt in Settings").to_string(),
            ),
            ConnectionState::Connecting => (
                p.accent_amber,
                if direct_only {
                    tr_text("Connecting · Local…").to_string()
                } else {
                    tr_text("Connecting…").to_string()
                },
                if direct_only {
                    tr_text("Connecting over direct local P2P (relays disabled) · Click for sync settings")
                        .to_string()
                } else {
                    tr_text("Connecting to phone · Click for sync settings").to_string()
                },
            ),
            ConnectionState::Connected {
                phone_name,
                direct,
                rtt_ms,
            } => {
                let batt = self
                    .phone_status
                    .as_ref()
                    .and_then(|s| s.battery_pct)
                    .map(|b| format!(" · {b}%"))
                    .unwrap_or_default();
                let rtt_str = rtt_ms
                    .map(|ms| format!(" · {ms} ms"))
                    .unwrap_or_default();
                if *direct {
                    let badge = if direct_only {
                        tr_text("Local")
                    } else {
                        tr_text("Direct")
                    };
                    let tip_msg = if direct_only {
                        tr_fmt(
                            "Local / Direct P2P only{} · Relays disabled · Click for sync settings",
                            &[&rtt_str],
                        )
                    } else {
                        tr_fmt(
                            "Direct peer-to-peer{} · Click for sync settings",
                            &[&rtt_str],
                        )
                    };
                    (
                        p.accent_green,
                        format!("{phone_name} · {badge}{batt}"),
                        tip_msg,
                    )
                } else {
                    (
                        p.accent_amber,
                        tr_fmt("{} · Relayed{}", &[&phone_name, &batt]),
                        tr_fmt(
                            "End-to-end encrypted via Iroh relay{} · Click for sync settings",
                            &[&rtt_str],
                        ),
                    )
                }
            }
            ConnectionState::Offline { phone_name, reason } => {
                let q = self.outbox.len();
                let q_suffix = if q > 0 {
                    tr_fmt(" · {} queued", &[&q])
                } else {
                    String::new()
                };
                let mode_suffix = if direct_only {
                    tr_text(" · Local only")
                } else {
                    ""
                };
                (
                    p.accent_red,
                    format!("{phone_name} · Offline{mode_suffix}{q_suffix}"),
                    tr_fmt("Offline ({}) · Click for sync settings", &[&reason]),
                )
            }
        };

        let win_w = f32::from(window.viewport_size().width).max(600.0);
        let pill_w = (win_w * 0.36).clamp(200.0, 320.0);
        // TitleBar starts our child at x = 80px on macOS (traffic lights) and 12px on Windows/Linux
        let bar_x0 = if cfg!(target_os = "macos") { 80.0 } else { 12.0 };
        let pill_left_win = ((win_w - pill_w) * 0.5).max(bar_x0 + 120.0);
        let pill_left_rel = (pill_left_win - bar_x0).max(0.0);
        // Left wing starts at bar_x0 + 12px (`px_3`), so stop cleanly 8px before the search pill
        let left_max_w = (pill_left_win - 8.0 - (bar_x0 + 12.0)).max(64.0);
        // Right wing sits between the search pill and the native window controls (Windows/Linux)
        let bar_right_pad = if cfg!(target_os = "macos") { 12.0 } else { 150.0 };
        let right_max_w =
            (win_w - bar_right_pad - 12.0 - (pill_left_win + pill_w + 8.0)).max(28.0);
        let update_pill_avail_w = right_max_w - 36.0;
        let nav_update_info: Option<(String, String, String)> =
            match self.effective_update_status(cx) {
                UpdateStatus::Available(v) => Some((
                    tr_text("Update available").to_string(),
                    tr_text("Update").to_string(),
                    tr_fmt("Skriv v{} available — click to update", &[&v]),
                )),
                UpdateStatus::Downloading { downloaded, total } => {
                    let pct = updater::progress_percent(downloaded, total);
                    let full = match pct {
                        Some(n) => tr_fmt("Downloading {}%…", &[&n]),
                        None => tr_text("Downloading…").to_string(),
                    };
                    let compact = match pct {
                        Some(n) => format!("{n}%…"),
                        None => tr_text("Updating…").to_string(),
                    };
                    Some((
                        full,
                        compact,
                        tr_text("Downloading Skriv update…").to_string(),
                    ))
                }
                UpdateStatus::Installing => Some((
                    tr_text("Installing…").to_string(),
                    tr_text("Installing").to_string(),
                    tr_text("Verifying and installing Skriv update…").to_string(),
                )),
                UpdateStatus::Staged(v) => Some((
                    tr_text("Restart to update").to_string(),
                    tr_text("Restart").to_string(),
                    tr_fmt("Skriv v{} ready — click to restart", &[&v]),
                )),
                _ => None,
            };
        let show_nav_update_pill =
            nav_update_info.is_some() && update_pill_avail_w >= 76.0 * self.ui_scale;
        let use_full_update_label = update_pill_avail_w >= 136.0 * self.ui_scale;
        let show_settings_update_dot = nav_update_info.is_some() && !show_nav_update_pill;
        let settings_tip = match (&nav_update_info, show_settings_update_dot) {
            (Some((_, _, tip_msg)), true) => tr_fmt("Settings · {}", &[tip_msg]),
            _ => tr_text("Settings").to_string(),
        };

        TitleBar::new().h(self.sp(38.)).child(
            div()
                .relative()
                .flex()
                .items_center()
                .justify_between()
                .size_full()
                .px_3()
                // Left: brand + live sync status (uses exact full width up to 8px before search pill)
                .child(
                    div()
                        .max_w(px(left_max_w))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .flex_shrink_0()
                                .font_family(MONO_FONT_FAMILY)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.fg_primary)
                                .child("SKRIV"),
                        )
                        .child(
                            div()
                                .id("nav-sync-status")
                                .track_focus(&self.focus_for("nav-sync-status", cx))
                                .min_w_0()
                                .occlude()
                                .cursor_pointer()
                                .px_2()
                                .py_0p5()
                                .rounded(px(999.))
                                .border_1()
                                .border_color(gpui_kit::transparent_black())
                                .hover(move |s| s.bg(p.bg_surface_hover))
                                .focus_visible(focus_ring(p))
                                .tooltip(tip_string(status_tip))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_settings_modal(window, cx);
                                }))
                                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                    if is_activate_key(ev) {
                                        this.open_settings_modal(window, cx);
                                        cx.stop_propagation();
                                    }
                                }))
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(dot_color),
                                )
                                .child(
                                    div()
                                        .min_w_0()
                                        .text_xs()
                                        .text_color(p.fg_muted)
                                        .truncate()
                                        .child(status_label),
                                ),
                        ),
                )
                // Center: absolute-pinned search pill at exact window W/2 (0px shift, exact 8px clearance)
                .child(
                    div()
                        .id("nav-global-search")
                        .track_focus(&self.focus_for("nav-global-search", cx))
                        .absolute()
                        .left(px(pill_left_rel))
                        .top((self.sp(38.) - self.sp(25.)) * 0.5)
                        .w(px(pill_w))
                        .h(self.sp(25.))
                        .occlude()
                        .cursor_pointer()
                        .px_2p5()
                        .rounded(px(7.))
                        .bg(p.bg_surface)
                        .border_1()
                        .border_color(p.border_hairline)
                        .hover(move |s| s.bg(p.bg_surface_hover).border_color(p.border_strong))
                        .focus_visible(focus_ring(p))
                        .tooltip(tip_string(tr_fmt(
                            "Search conversations, messages & commands ({})",
                            &[&K_SEARCH],
                        )))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_quick_switcher(window, cx);
                        }))
                        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                            if is_activate_key(ev) {
                                this.open_quick_switcher(window, cx);
                                cx.stop_propagation();
                            }
                        }))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(icons::search(12. * self.ui_scale, p.fg_muted))
                                .child(
                                    div()
                                        .text_xs()
                                        .line_height(rems(14. / 16.))
                                        .text_color(p.fg_muted)
                                        .truncate()
                                        .child(tr_text("Search conversations & messages…")),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .h(self.sp(17.))
                                .px_1p5()
                                .rounded(px(4.))
                                .bg(p.bg_canvas)
                                .border_1()
                                .border_color(p.border_hairline)
                                .flex()
                                .items_center()
                                .justify_center()
                                .font_family(MONO_FONT_FAMILY)
                                .text_size(rems(10. / 16.))
                                .line_height(rems(10. / 16.))
                                .text_color(p.fg_muted)
                                .child(K_SEARCH),
                        ),
                )
                // Right: optional update indicator pill + settings button
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .when_some(
                                    if show_nav_update_pill {
                                        nav_update_info.clone()
                                    } else {
                                        None
                                    },
                                    |row, (full_lbl, compact_lbl, tip_msg)| {
                                        let label = if use_full_update_label {
                                            full_lbl
                                        } else {
                                            compact_lbl
                                        };
                                        row.child(
                                            div()
                                                .id("nav-update-pill")
                                                .track_focus(
                                                    &self.focus_for("nav-update-pill", cx),
                                                )
                                                .cursor_pointer()
                                                .h(self.sp(24.))
                                                .px_2p5()
                                                .rounded(px(999.))
                                                .bg(p.bg_surface)
                                                .border_1()
                                                .border_color(p.border_hairline)
                                                .hover(move |s| {
                                                    s.bg(p.bg_surface_hover)
                                                        .border_color(p.border_strong)
                                                })
                                                .focus_visible(focus_ring(p))
                                                .tooltip(tip_string(tip_msg))
                                                .flex()
                                                .items_center()
                                                .gap_1p5()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.toggle_update_popover(cx);
                                                }))
                                                .on_key_down(cx.listener(
                                                    |this, ev: &KeyDownEvent, _, cx| {
                                                        if is_activate_key(ev) {
                                                            this.toggle_update_popover(cx);
                                                            cx.stop_propagation();
                                                        }
                                                    },
                                                ))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .size(px(6.))
                                                        .rounded_full()
                                                        .bg(p.accent_green),
                                                )
                                                .child(
                                                    div()
                                                        .text_xs()
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(p.fg_primary)
                                                        .child(label),
                                                ),
                                        )
                                    },
                                )
                                .child(
                                    div()
                                        .id("sync-settings")
                                        .relative()
                                        .track_focus(&self.focus_for("sync-settings", cx))
                                        .cursor_pointer()
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(gpui_kit::transparent_black())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(move |s| s.bg(p.bg_surface_hover))
                                        .focus_visible(focus_ring(p))
                                        .tooltip(tip_string(settings_tip))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.open_settings_modal(window, cx);
                                        }))
                                        .on_key_down(cx.listener(
                                            |this, ev: &KeyDownEvent, window, cx| {
                                                if is_activate_key(ev) {
                                                    this.open_settings_modal(window, cx);
                                                    cx.stop_propagation();
                                                }
                                            },
                                        ))
                                        .child(icons::settings(14., p.fg_secondary))
                                        .when(show_settings_update_dot, |btn| {
                                            btn.child(
                                                div()
                                                    .absolute()
                                                    .top(px(4.))
                                                    .right(px(4.))
                                                    .size(px(6.))
                                                    .rounded_full()
                                                    .bg(p.accent_green),
                                            )
                                        }),
                                ),
                        ),
                ),
        )
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();

        let visible_threads: Vec<&ThreadSummary> = self
            .threads
            .iter()
            .filter(|t| match self.filter {
                SidebarFilter::All => !t.archived,
                SidebarFilter::Unread => !t.archived && t.unread_count > 0,
                SidebarFilter::Archived => t.archived,
            })
            .collect();

        let unread_total: usize = self
            .threads
            .iter()
            .filter(|t| !t.archived && t.unread_count > 0)
            .count();

        let filter_btn =
            |label: String, id_key: &'static str, target: SidebarFilter, cx: &mut Context<Self>| {
                let active = self.filter == target;
                let fh = self.focus_for(id_key, cx);
                div()
                    .id(SharedString::from(format!("flt-{id_key}")))
                    .track_focus(&fh)
                    .px_2p5()
                    .py_1()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .bg(if active {
                        p.bg_surface_selected
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .border_1()
                    .border_color(if active {
                        p.border_strong
                    } else {
                        gpui_kit::transparent_black()
                    })
                    .text_color(if active { p.fg_primary } else { p.fg_muted })
                    .hover(move |s| s.bg(p.bg_surface_hover))
                    .focus_visible(focus_ring(p))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.filter = target;
                        cx.notify();
                    }))
                    .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, _, cx| {
                        if is_activate_key(ev) {
                            this.filter = target;
                            cx.notify();
                            cx.stop_propagation();
                        }
                    }))
                    .child(label)
            };

        let unread_label = if unread_total > 0 {
            tr_fmt("Unread ({})", &[&unread_total])
        } else {
            tr_text("Unread").to_string()
        };

        let mut list_items: Vec<AnyElement> = Vec::new();
        if self.composing_new {
            let rcpt_preview = if self.new_recipients.is_empty() {
                tr_text("Choose recipients…").to_string()
            } else {
                let names: Vec<String> = self
                    .new_recipients
                    .iter()
                    .map(|r| self.resolve_contact_name(r))
                    .collect();
                tr_fmt("To: {}", &[&names.join(", ")])
            };
            list_items.push(
                div()
                    .id("sidebar-compose-row")
                    .relative()
                    .px_3()
                    .py_2p5()
                    .rounded(px(8.))
                    .bg(p.bg_surface_selected)
                    .border_1()
                    .border_color(p.border_strong)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .absolute()
                            .left(px(3.))
                            .top(px(9.))
                            .bottom(px(9.))
                            .w(px(3.))
                            .rounded_full()
                            .bg(p.accent_blue),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.fg_primary)
                                    .child(tr_text("New message")),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.fg_muted)
                                    .truncate()
                                    .child(rcpt_preview),
                            ),
                    )
                    .child(
                        div()
                            .id("sidebar-compose-cancel")
                            .cursor_pointer()
                            .size(px(22.))
                            .rounded(px(5.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(p.bg_surface_hover))
                            .tooltip(tip(tr_text("Discard (Esc)")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.composing_new = false;
                                cx.notify();
                            }))
                            .child(icons::x(12., p.fg_muted)),
                    )
                    .into_any_element(),
            );
        }

        if visible_threads.is_empty() && !self.composing_new {
            list_items.push(
                div()
                    .p_6()
                    .text_center()
                    .text_xs()
                    .text_color(p.fg_muted)
                    .child(tr_text("No conversations"))
                    .into_any_element(),
            );
        } else {
            let roving_tid = self
                .selected_thread_id
                .filter(|id| visible_threads.iter().any(|t| t.id == *id))
                .or_else(|| visible_threads.first().map(|t| t.id));
            for (idx, t) in visible_threads.iter().enumerate() {
                let show_pin_rule = t.pinned
                    && visible_threads
                        .get(idx + 1)
                        .is_some_and(|next| !next.pinned);
                let is_roving_stop = roving_tid == Some(t.id);
                list_items.push(self.render_thread_row(t, show_pin_rule, is_roving_stop, p, cx));
            }
        }

        div()
            .flex()
            .flex_col()
            .w(self.sp(316.).min(px(400.)))
            .h_full()
            .bg(p.bg_sidebar)
            .border_r_1()
            .border_color(p.border_hairline)
            .child(
                div()
                    .h(self.sp(46.))
                    .flex_shrink_0()
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .border_b_1()
                    .border_color(p.border_hairline)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(filter_btn(tr_text("All").into(), "all", SidebarFilter::All, cx))
                            .child(filter_btn(
                                unread_label,
                                "unread",
                                SidebarFilter::Unread,
                                cx,
                            ))
                            .child(filter_btn(
                                tr_text("Archived").into(),
                                "arch",
                                SidebarFilter::Archived,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .id("sidebar-new-msg")
                            .track_focus(&self.focus_for("sidebar-new-msg", cx))
                            .cursor_pointer()
                            .size(px(28.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(if self.composing_new {
                                p.bg_surface_selected
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .border_1()
                            .border_color(if self.composing_new {
                                p.border_strong
                            } else {
                                gpui_kit::transparent_black()
                            })
                            .hover(move |s| s.bg(p.bg_surface_hover))
                            .focus_visible(focus_ring(p))
                            .tooltip(tip_string(tr_fmt("New message ({})", &[&K_NEW_MSG])))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_new_message_pane(window, cx);
                            }))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                                if is_activate_key(ev) {
                                    this.open_new_message_pane(window, cx);
                                    cx.stop_propagation();
                                }
                            }))
                            .child(icons::compose(
                                14.,
                                if self.composing_new {
                                    p.fg_primary
                                } else {
                                    p.fg_secondary
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("sidebar-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.sidebar_scroll)
                            .p_2()
                            .pr_3()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(list_items),
                    )
                    .vertical_scrollbar(&self.sidebar_scroll),
            )
    }

    fn render_thread_row(
        &self,
        t: &ThreadSummary,
        show_pin_rule: bool,
        is_roving_stop: bool,
        p: PostPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tid = t.id;
        let selected = !self.composing_new && self.selected_thread_id == Some(tid);
        let roving_fh = is_roving_stop.then(|| self.focus_for("sidebar-active-thread", cx));
        let active_draft = self.drafts.get(&tid).filter(|d| !d.trim().is_empty());
        let has_draft_atts = self
            .draft_attachments
            .get(&tid)
            .is_some_and(|v| !v.is_empty());
        let snippet = if let Some(d) = active_draft {
            tr_fmt("Draft: {}", &[&d.trim()])
        } else if has_draft_atts {
            tr_text("Draft: Photo").to_string()
        } else {
            t.snippet.clone()
        };

        let is_thread_menu_open = self.thread_menu_id == Some(tid);
        let confirm_thr_del = is_thread_menu_open && self.thread_menu_confirm_delete;
        let is_pinned = t.pinned;
        let is_muted = t.muted;
        let is_archived = t.archived;
        let is_unread = t.unread_count > 0;
        let last_msg_ms = t.last_msg_ms;

        let row = div()
            .id(SharedString::from(format!("thr-{tid}")))
            .relative()
            .px_3()
            .py_2()
            .rounded(px(8.))
            .cursor_pointer()
            .bg(if selected {
                p.bg_surface_selected
            } else {
                gpui_kit::transparent_black()
            })
            .border_1()
            .border_color(if selected {
                p.border_strong
            } else {
                gpui_kit::transparent_black()
            })
            .when_some(roving_fh, |el, fh| {
                el.track_focus(&fh).focus_visible(focus_ring(p))
            })
            .hover(move |s| if selected { s } else { s.bg(p.bg_surface_hover) })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    this.thread_menu_id = Some(tid);
                    this.thread_menu_confirm_delete = false;
                    this.msg_menu_id = None;
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.thread_menu_id = None;
                this.thread_menu_confirm_delete = false;
                this.highlighted_msg_id = None;
                this.select_thread(tid, Some(window), cx);
            }))
            .when(is_thread_menu_open, |el| {
                el.child(
                    deferred(
                        div()
                            .id(SharedString::from(format!("thr-pop-{tid}")))
                            .absolute()
                            .top(px(36.))
                            .right(px(8.))
                            .w(px(176.))
                            .p_1p5()
                            .rounded(px(10.))
                            .bg(p.bg_surface)
                            .border_1()
                            .border_color(p.border_strong)
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .id(SharedString::from(format!("thr-unread-{tid}")))
                                    .cursor_pointer()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(6.))
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.thread_menu_id = None;
                                        let now = skriv_sync::now_ms();
                                        let next_unread = !is_unread;
                                        let _ = this.engine.store().set_thread_unread(tid, next_unread, now);
                                        if next_unread {
                                            if this.selected_thread_id == Some(tid) {
                                                this.selected_thread_id = None;
                                            }
                                            let engine = this.engine.clone();
                                            this.rt.spawn(async move {
                                                let _ = engine.mark_thread_read(tid, 0).await;
                                            });
                                        } else {
                                            notifications::clear_thread(tid);
                                            let engine = this.engine.clone();
                                            let ts = last_msg_ms.max(now);
                                            this.rt.spawn(async move {
                                                let _ = engine.mark_thread_read(tid, ts).await;
                                            });
                                        }
                                        this.reload_from_store(false, cx);
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .size(px(13.))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                div()
                                                    .size(px(8.))
                                                    .rounded_full()
                                                    .bg(if is_unread {
                                                        gpui_kit::transparent_black()
                                                    } else {
                                                        p.accent_blue
                                                    })
                                                    .border_1()
                                                    .border_color(if is_unread {
                                                        p.fg_secondary
                                                    } else {
                                                        p.accent_blue
                                                    }),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(p.fg_primary)
                                            .child(if is_unread {
                                                tr_text("Mark read")
                                            } else {
                                                tr_text("Mark unread")
                                            }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("thr-pin-{tid}")))
                                    .cursor_pointer()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(6.))
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.thread_menu_id = None;
                                        this.toggle_thread_flag(
                                            tid,
                                            Some(!is_pinned),
                                            None,
                                            None,
                                            cx,
                                        );
                                    }))
                                    .child(icons::pin(13., p.fg_secondary))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(p.fg_primary)
                                            .child(if is_pinned {
                                            tr_text("Unpin")
                                        } else {
                                            tr_text("Pin")
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("thr-mute-{tid}")))
                                    .cursor_pointer()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(6.))
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.thread_menu_id = None;
                                        this.toggle_thread_flag(
                                            tid,
                                            None,
                                            Some(!is_muted),
                                            None,
                                            cx,
                                        );
                                    }))
                                    .child(if is_muted {
                                        icons::bell(13., p.fg_secondary)
                                    } else {
                                        icons::bell_off(13., p.fg_secondary)
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(p.fg_primary)
                                            .child(if is_muted {
                                            tr_text("Unmute")
                                        } else {
                                            tr_text("Mute")
                                        }),
                                    ),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("thr-arch-{tid}")))
                                    .cursor_pointer()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(6.))
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.thread_menu_id = None;
                                        this.toggle_thread_flag(
                                            tid,
                                            None,
                                            None,
                                            Some(!is_archived),
                                            cx,
                                        );
                                    }))
                                    .child(icons::archive(13., p.fg_secondary))
                                    .child(div().text_xs().text_color(p.fg_primary).child(
                                        if is_archived {
                                            tr_text("Unarchive")
                                        } else {
                                            tr_text("Archive")
                                        },
                                    )),
                            )
                            .child(div().w_full().h(px(1.)).my_0p5().bg(p.border_hairline))
                            .child(
                                div()
                                    .id(SharedString::from(format!("thr-del-{tid}")))
                                    .cursor_pointer()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(6.))
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.thread_menu_confirm_delete {
                                            this.thread_menu_id = None;
                                            this.thread_menu_confirm_delete = false;
                                            let engine = this.engine.clone();
                                            this.rt.spawn(async move {
                                                let _ = engine.delete_thread(tid).await;
                                            });
                                            if this.selected_thread_id == Some(tid) {
                                                this.selected_thread_id = None;
                                            }
                                            cx.notify();
                                        } else {
                                            this.thread_menu_confirm_delete = true;
                                            cx.notify();
                                        }
                                    }))
                                    .child(icons::trash(13., p.accent_red))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(if confirm_thr_del {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(p.accent_red)
                                            .child(if confirm_thr_del {
                                                tr_text("Confirm delete")
                                            } else {
                                                tr_text("Delete")
                                            }),
                                    ),
                            ),
                    )
                    .with_priority(LAYER_POPOVER),
                )
            })
            .when(selected, |el| {
                el.child(
                    div()
                        .absolute()
                        .left(px(3.))
                        .top(px(9.))
                        .bottom(px(9.))
                        .w(px(3.))
                        .rounded_full()
                        .bg(p.fg_primary),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.fg_primary)
                                    .truncate()
                                    .child(t.display_name.clone()),
                            )
                            .when(t.is_group, |el| {
                                el.child(icons::users(12., p.fg_muted).flex_shrink_0())
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(MONO_FONT_FAMILY)
                            .text_xs()
                            .text_color(p.fg_muted)
                            .child(format_short_time(t.last_msg_ms)),
                    ),
            )
            .child(
                div()
                    .mt_0p5()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .text_color(if active_draft.is_some() || has_draft_atts {
                                p.accent_blue
                            } else if t.unread_count > 0 {
                                p.fg_primary
                            } else {
                                p.fg_muted
                            })
                            .font_weight(if t.unread_count > 0 {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .truncate()
                            .child(snippet),
                    )
                    .when(t.muted || t.unread_count > 0, |el| {
                        el.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .flex_shrink_0()
                                .when(t.muted, |r| {
                                    r.child(icons::bell_off(12., p.fg_muted).flex_shrink_0())
                                })
                                .when(t.unread_count == 1, |r| {
                                    r.child(
                                        div().size(px(8.)).rounded_full().bg(if t.muted {
                                            p.fg_muted
                                        } else {
                                            p.accent_blue
                                        }),
                                    )
                                })
                                .when(t.unread_count > 1, |r| {
                                    r.child(
                                        div()
                                            .min_w(self.sp(18.))
                                            .h(self.sp(16.))
                                            .px_1()
                                            .rounded(px(999.))
                                            .bg(if t.muted { p.fg_muted } else { p.accent_blue })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(rems(10. / 16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(0xFFFFFF))
                                            .child(t.unread_count.to_string()),
                                    )
                                }),
                        )
                    }),
            );

        if show_pin_rule {
            div()
                .flex()
                .flex_col()
                .child(row)
                .child(div().mx_2().my_1p5().h(px(1.)).bg(p.border_strong))
                .into_any_element()
        } else {
            row.into_any_element()
        }
    }

    fn render_unpaired_onboarding(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let field_label = |text: &'static str| {
            div()
                .font_family(MONO_FONT_FAMILY)
                .text_size(rems(10.5 / 16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.fg_muted)
                .child(text)
        };

        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .p_6()
            .bg(p.bg_canvas)
            .child(
                div()
                    .w(px(500.))
                    .p_6()
                    .rounded(px(12.))
                    .bg(p.bg_surface)
                    .border_1()
                    .border_color(p.border_hairline)
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xl()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.fg_primary)
                                    .child(tr_text("Pair your Mudita Kompakt")),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(p.fg_muted)
                                    .child(tr_text(
                                        "Open Skriv → Settings → Desktop Sync → Scan desktop QR on your Kompakt.",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .p_3()
                                    .rounded(px(12.))
                                    .bg(rgb(0xFFFFFF))
                                    .border_1()
                                    .border_color(p.border_hairline)
                                    .size(px(364.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .children(if let Some(ref qr) = self.qr_code_path {
                                        let qr_zoom = qr.clone();
                                        vec![div()
                                            .id("qr-onboard-zoom")
                                            .cursor_pointer()
                                            .tooltip(tip(tr_text("Click to enlarge QR")))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.lightbox_path = Some(qr_zoom.clone());
                                                cx.notify();
                                            }))
                                            .child(
                                                img(qr.clone())
                                                    .size(px(340.))
                                                    .object_fit(ObjectFit::Contain),
                                            )
                                            .into_any_element()]
                                    } else {
                                        vec![div()
                                            .text_xs()
                                            .text_color(rgb(0x444444))
                                            .child(tr_text("Generating QR…"))
                                            .into_any_element()]
                                    }),
                            )
                            .child(
                                Button::new("refresh-qr-onboard")
                                    .xsmall()
                                    .ghost()
                                    .label(tr_text("Refresh QR code"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_desktop_qr(cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(p.border_hairline)
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(field_label(tr_text("OR PASTE PHONE TICKET")))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex_1()
                                            .child(Input::new(&self.ticket_input).small().h(self.sp(32.))),
                                    )
                                    .child(
                                        Button::new("pair-submit")
                                            .primary()
                                            .small()
                                            .h(self.sp(32.))
                                            .disabled(self.pairing_busy)
                                            .label(if self.pairing_busy {
                                                tr_text("Pairing…")
                                            } else {
                                                tr_text("Pair")
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.start_pairing(window, cx);
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(190.))
                                    .child(Input::new(&self.device_name_input).small().h(self.sp(32.))),
                            )
                            .child(
                                Button::new("demo-preview")
                                    .outline()
                                    .small()
                                    .h(self.sp(32.))
                                    .label(tr_text("Preview sample inbox"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.load_demo_data(cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_thread_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let Some(tid) = self.selected_thread_id else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .bg(p.bg_canvas)
                .text_sm()
                .text_color(p.fg_muted)
                .child(tr_text("Select a conversation"))
                .into_any_element();
        };
        let Some(thread) = self.threads.iter().find(|t| t.id == tid).cloned() else {
            return div().flex_1().bg(p.bg_canvas).into_any_element();
        };

        let pending_for_thread: Vec<&OutboxEntry> = self
            .outbox
            .iter()
            .filter(|o| o.recipients == thread.recipients)
            .collect();

        let staged_for_thread: Vec<DraftAttachmentMeta> = self
            .draft_attachments
            .get(&tid)
            .cloned()
            .unwrap_or_default();
        let has_staged = !staged_for_thread.is_empty();

        let draft_len = self.composer_input.read(cx).value().chars().count();
        let seg_hint = if draft_len > 120 {
            let segs = (draft_len / 153) + 1;
            Some(tr_fmt("{} chars · {} SMS", &[&draft_len, &segs]))
        } else {
            None
        };

        let dist_from_bottom =
            self.messages_scroll.max_offset().y + self.messages_scroll.offset().y;
        let show_jump_bottom = self.history_has_newer
            || (!self.check_timeline_resize
                && !self.pending_scroll_bottom
                && self.messages_scroll.max_offset().y > px(40.0)
                && dist_from_bottom > px(80.0));

        let weak_for_paste = cx.entity().downgrade();

        div()
            .flex_1()
            .flex()
            .flex_col()
            .h_full()
            .min_w_0()
            .bg(p.bg_canvas)
            // Drag-and-drop photos/files onto the conversation pane
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                let files: Vec<PathBuf> = paths
                    .paths()
                    .iter()
                    .filter(|p| p.is_file())
                    .cloned()
                    .collect();
                if !files.is_empty() {
                    this.stage_draft_files(files, cx);
                }
            }))
            // Thread header (exact same height as sidebar header so the horizontal divider aligns!)
            .child({
                let participants: Vec<(Option<String>, String)> = thread
                    .recipients
                    .iter()
                    .map(|r| self.resolve_contact_info(r))
                    .collect();
                let is_group = thread.is_group || participants.len() > 1;
                let all_numbers_display = participants
                    .iter()
                    .map(|(_, disp)| disp.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                let info_open = self.thread_info_open;
                let saved_single_name = if !is_group {
                    participants.first().and_then(|(n, _)| n.clone())
                } else {
                    None
                };

                div()
                    .h(self.sp(46.))
                    .flex_shrink_0()
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .border_b_1()
                    .border_color(p.border_hairline)
                    .bg(p.bg_sidebar)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .id("hdr-contact-btn")
                                    .track_focus(&self.focus_for("hdr-contact-btn", cx))
                                    .cursor_pointer()
                                    .max_w_full()
                                    .px_2()
                                    .py_1()
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(if info_open {
                                        p.border_strong
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .bg(if info_open {
                                        p.bg_surface_selected
                                    } else {
                                        gpui_kit::transparent_black()
                                    })
                                    .hover(move |s| {
                                        if info_open {
                                            s
                                        } else {
                                            s.bg(p.bg_surface_hover)
                                        }
                                    })
                                    .focus_visible(focus_ring(p))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.thread_info_open = !this.thread_info_open;
                                        this.msg_menu_id = None;
                                        this.thread_menu_id = None;
                                        cx.notify();
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, ev: &KeyDownEvent, _, cx| {
                                            if is_activate_key(ev) {
                                                this.thread_info_open = !this.thread_info_open;
                                                cx.notify();
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.fg_primary)
                                            .truncate()
                                            .child(thread.display_name.clone()),
                                    )
                                    .when(thread.muted, |el| {
                                        el.child(icons::bell_off(13., p.fg_muted).flex_shrink_0())
                                    })
                                    .child(
                                        if info_open {
                                            icons::chevron_up(12., p.fg_muted)
                                        } else {
                                            icons::chevron_down(12., p.fg_muted)
                                        }
                                        .flex_shrink_0(),
                                    ),
                            )
                            // Anchored Contact / Group Info popover (selectable text + one-click copy)
                            .when(info_open, |el| {
                                el.child(
                                    deferred(
                                        div()
                                            .id("hdr-info-popover")
                                            .absolute()
                                            .top(px(38.))
                                            .left(px(0.))
                                            .w(self.sp(300.))
                                            .rounded(px(10.))
                                            .bg(p.bg_surface)
                                            .border_1()
                                            .border_color(p.border_strong)
                                            .occlude()
                                            .overflow_hidden()
                                            .flex()
                                            .flex_col()
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_scroll(|_, _, cx| cx.stop_propagation())
                                            // 1:1 saved contact name header (skipped for unsaved raw numbers to avoid duplicating the number)
                                            .when_some(saved_single_name, |card, cname| {
                                                let initials = contact_initials(&cname);
                                                card.child(
                                                    div()
                                                        .px_3p5()
                                                        .py_3()
                                                        .border_b_1()
                                                        .border_color(p.border_hairline)
                                                        .flex()
                                                        .items_center()
                                                        .gap_2p5()
                                                        .child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .size(self.sp(30.))
                                                                .rounded_full()
                                                                .bg(p.bg_canvas)
                                                                .border_1()
                                                                .border_color(p.border_strong)
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .text_xs()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(p.fg_primary)
                                                                .child(initials),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .text_sm()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(p.fg_primary)
                                                                .child(selectable_plain(
                                                                    SharedString::from(format!(
                                                                        "info-name-{tid}"
                                                                    )),
                                                                    &cname,
                                                                )),
                                                        ),
                                                )
                                            })
                                            // Group header: participant count + Copy all
                                            .when(is_group, |card| {
                                                let copy_all = all_numbers_display.clone();
                                                card.child(
                                                    div()
                                                        .px_3p5()
                                                        .py_2p5()
                                                        .border_b_1()
                                                        .border_color(p.border_hairline)
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap_2()
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap_1p5()
                                                                .child(icons::users(
                                                                    13.,
                                                                    p.fg_muted,
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .font_weight(
                                                                            FontWeight::MEDIUM,
                                                                        )
                                                                        .text_color(p.fg_secondary)
                                                                        .child(tr_fmt(
                                                                            "{} people",
                                                                            &[&participants.len()],
                                                                        )),
                                                                ),
                                                        )
                                                        .when(!copy_all.is_empty(), |row| {
                                                            let copied = self.is_copied("info-copy-all");
                                                            row.child(
                                                                div()
                                                                    .id("info-copy-all")
                                                                    .cursor_pointer()
                                                                    .px_1p5()
                                                                    .py_0p5()
                                                                    .rounded(px(4.))
                                                                    .hover(move |s| {
                                                                        s.bg(p.bg_surface_hover)
                                                                    })
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap_1()
                                                                    .text_xs()
                                                                    .text_color(if copied {
                                                                        p.accent_green
                                                                    } else {
                                                                        p.accent_blue
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        move |this, _, _, cx| {
                                                                            this.copy_text(
                                                                                copy_all.clone(),
                                                                                "info-copy-all",
                                                                                cx,
                                                                            );
                                                                        },
                                                                    ))
                                                                    .when(copied, |el| {
                                                                        el.child(icons::check(
                                                                            12.,
                                                                            p.accent_green,
                                                                        ))
                                                                    })
                                                                    .child(if copied {
                                                                        tr_text("Copied")
                                                                    } else {
                                                                        tr_text("Copy all")
                                                                    }),
                                                            )
                                                        }),
                                                )
                                            })
                                            // Selectable phone number(s) / participant rows
                                            .child(
                                                div()
                                                    .id("info-rcpts-scroll")
                                                    .max_h(self.sp(260.))
                                                    .overflow_y_scroll()
                                                    .flex()
                                                    .flex_col()
                                                    .children(
                                                        participants
                                                            .into_iter()
                                                            .enumerate()
                                                            .map(|(i, (cname, disp))| {
                                                                let num_copy = disp.clone();
                                                                div()
                                                                    .id(SharedString::from(format!(
                                                                        "info-rcpt-{tid}-{i}"
                                                                    )))
                                                                    .when(i > 0, |el| {
                                                                        el.border_t_1()
                                                                            .border_color(
                                                                                p.border_hairline,
                                                                            )
                                                                    })
                                                                    .px_3p5()
                                                                    .py_2p5()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_2()
                                                                    .child(
                                                                        div()
                                                                            .flex_1()
                                                                            .min_w_0()
                                                                            .flex()
                                                                            .flex_col()
                                                                            .gap_0p5()
                                                                            .when(
                                                                                is_group
                                                                                    && cname.is_some(),
                                                                                |col| {
                                                                                    let n = cname
                                                                                        .as_deref()
                                                                                        .unwrap_or("");
                                                                                    col.child(
                                                                                        div()
                                                                                            .text_xs()
                                                                                            .font_weight(FontWeight::MEDIUM)
                                                                                            .text_color(p.fg_primary)
                                                                                            .child(selectable_plain(
                                                                                                SharedString::from(format!("info-rn-{tid}-{i}")),
                                                                                                n,
                                                                                            )),
                                                                                    )
                                                                                },
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .font_family(MONO_FONT_FAMILY)
                                                                                    .text_xs()
                                                                                    .text_color(if is_group && cname.is_some() {
                                                                                        p.fg_muted
                                                                                    } else {
                                                                                        p.fg_primary
                                                                                    })
                                                                                    .child(selectable_plain(
                                                                                        SharedString::from(format!("info-rp-{tid}-{i}")),
                                                                                        &disp,
                                                                                    )),
                                                                            ),
                                                                    )
                                                                    .child({
                                                                        let cp_key = format!("info-cp-{tid}-{i}");
                                                                        let copied = self.is_copied(&cp_key);
                                                                        div()
                                                                            .id(SharedString::from(
                                                                                cp_key.clone(),
                                                                            ))
                                                                            .cursor_pointer()
                                                                            .flex_shrink_0()
                                                                            .size(px(26.))
                                                                            .rounded(px(6.))
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_center()
                                                                            .hover(move |s| {
                                                                                s.bg(p.bg_surface_hover)
                                                                            })
                                                                            .tooltip(tip(if copied {
                                                                                tr_text("Copied")
                                                                            } else {
                                                                                tr_text("Copy number")
                                                                            }))
                                                                            .on_click(
                                                                                cx.listener(
                                                                                    move |this,
                                                                                          _,
                                                                                          _,
                                                                                          cx| {
                                                                                        this.copy_text(
                                                                                            num_copy.clone(),
                                                                                            cp_key.clone(),
                                                                                            cx,
                                                                                        );
                                                                                    },
                                                                                ),
                                                                            )
                                                                            .child(if copied {
                                                                                icons::check(
                                                                                    13.,
                                                                                    p.accent_green,
                                                                                )
                                                                            } else {
                                                                                icons::copy(
                                                                                    13.,
                                                                                    p.fg_secondary,
                                                                                )
                                                                            })
                                                                    })
                                                            }),
                                                    ),
                                            ),
                                    )
                                    .with_priority(LAYER_POPOVER),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("btn-find-thread")
                                    .track_focus(&self.focus_for("btn-find-thread", cx))
                                    .cursor_pointer()
                                    .size(px(28.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .when(self.thread_find_open, |el| {
                                        el.bg(p.bg_surface_selected)
                                    })
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .focus_visible(focus_ring(p))
                                    .tooltip(tip_string(tr_fmt("Find in conversation ({})", &[&K_FIND])))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.thread_find_open {
                                            this.close_thread_find(Some(window), cx);
                                        } else {
                                            this.open_thread_find(window, cx);
                                        }
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, ev: &KeyDownEvent, window, cx| {
                                            if is_activate_key(ev) {
                                                if this.thread_find_open {
                                                    this.close_thread_find(Some(window), cx);
                                                } else {
                                                    this.open_thread_find(window, cx);
                                                }
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(icons::search(
                                        14.,
                                        if self.thread_find_open {
                                            p.fg_primary
                                        } else {
                                            p.fg_muted
                                        },
                                    )),
                            )
                            .child({
                                let actions_open = self.hdr_actions_open;
                                let is_pinned = thread.pinned;
                                let is_muted = thread.muted;
                                let is_archived = thread.archived;
                                let confirm_del = self.confirm_delete_thread;
                                div()
                                    .relative()
                                    .child(
                                        div()
                                            .id("btn-thread-more")
                                            .track_focus(&self.focus_for("btn-thread-more", cx))
                                            .cursor_pointer()
                                            .size(px(28.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(if actions_open {
                                                p.border_strong
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .bg(if actions_open {
                                                p.bg_surface_selected
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(move |s| {
                                                if actions_open {
                                                    s
                                                } else {
                                                    s.bg(p.bg_surface_hover)
                                                }
                                            })
                                            .focus_visible(focus_ring(p))
                                            .when(!actions_open, |el| {
                                                el.tooltip(tip(tr_text("Conversation options")))
                                            })
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let next = !this.hdr_actions_open;
                                                this.dismiss_popovers();
                                                this.hdr_actions_open = next;
                                                this.confirm_delete_thread = false;
                                                cx.notify();
                                            }))
                                            .on_key_down(cx.listener(
                                                |this, ev: &KeyDownEvent, _, cx| {
                                                    if is_activate_key(ev) {
                                                        let next = !this.hdr_actions_open;
                                                        this.dismiss_popovers();
                                                        this.hdr_actions_open = next;
                                                        this.confirm_delete_thread = false;
                                                        cx.notify();
                                                        cx.stop_propagation();
                                                    }
                                                },
                                            ))
                                            .child(icons::ellipsis(
                                                15.,
                                                if actions_open {
                                                    p.fg_primary
                                                } else {
                                                    p.fg_muted
                                                },
                                            )),
                                    )
                                    .when(actions_open, |el| {
                                        el.child(
                                            deferred(
                                                div()
                                                    .id("hdr-actions-menu")
                                                    .absolute()
                                                    .top(px(34.))
                                                    .right(px(0.))
                                                    .w(self.sp(184.))
                                                    .p_1p5()
                                                    .rounded(px(10.))
                                                    .bg(p.bg_surface)
                                                    .border_1()
                                                    .border_color(p.border_strong)
                                                    .occlude()
                                                    .flex()
                                                    .flex_col()
                                                    .gap_0p5()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        |_, _, cx| cx.stop_propagation(),
                                                    )
                                                    .on_scroll(|_, _, cx| cx.stop_propagation())
                                                    .child(
                                                        div()
                                                            .id("hdr-act-unread")
                                                            .track_focus(&self.focus_for(
                                                                "hdr-act-unread",
                                                                cx,
                                                            ))
                                                            .cursor_pointer()
                                                            .px_2p5()
                                                            .py_1p5()
                                                            .rounded(px(6.))
                                                            .border_1()
                                                            .border_color(
                                                                gpui_kit::transparent_black(),
                                                            )
                                                            .hover(move |s| {
                                                                s.bg(p.bg_surface_hover)
                                                            })
                                                            .focus_visible(focus_ring(p))
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.hdr_actions_open = false;
                                                                    let now = skriv_sync::now_ms();
                                                                    let _ = this
                                                                        .engine
                                                                        .store()
                                                                        .set_thread_unread(
                                                                            tid, true, now,
                                                                        );
                                                                    this.selected_thread_id = None;
                                                                    let engine =
                                                                        this.engine.clone();
                                                                    this.rt.spawn(async move {
                                                                        let _ = engine
                                                                            .mark_thread_read(
                                                                                tid, 0,
                                                                            )
                                                                            .await;
                                                                    });
                                                                    this.reload_from_store(
                                                                        false, cx,
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .on_key_down(cx.listener(
                                                                move |this,
                                                                      ev: &KeyDownEvent,
                                                                      _,
                                                                      cx| {
                                                                    if is_activate_key(ev) {
                                                                        this.hdr_actions_open =
                                                                            false;
                                                                        let now = skriv_sync::now_ms();
                                                                        let _ = this
                                                                            .engine
                                                                            .store()
                                                                            .set_thread_unread(
                                                                                tid, true, now,
                                                                            );
                                                                        this.selected_thread_id =
                                                                            None;
                                                                        let engine =
                                                                            this.engine.clone();
                                                                        this.rt.spawn(async move {
                                                                            let _ = engine
                                                                                .mark_thread_read(
                                                                                    tid, 0,
                                                                                )
                                                                                .await;
                                                                        });
                                                                        this.reload_from_store(
                                                                            false, cx,
                                                                        );
                                                                        cx.notify();
                                                                        cx.stop_propagation();
                                                                    }
                                                                },
                                                            ))
                                                            .child(
                                                                div()
                                                                    .size(px(13.))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .child(
                                                                        div()
                                                                            .size(px(8.))
                                                                            .rounded_full()
                                                                            .bg(p.accent_blue),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(p.fg_primary)
                                                                    .child(tr_text("Mark unread")),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("hdr-act-pin")
                                                            .track_focus(&self.focus_for(
                                                                "hdr-act-pin",
                                                                cx,
                                                            ))
                                                            .cursor_pointer()
                                                            .px_2p5()
                                                            .py_1p5()
                                                            .rounded(px(6.))
                                                            .border_1()
                                                            .border_color(
                                                                gpui_kit::transparent_black(),
                                                            )
                                                            .hover(move |s| {
                                                                s.bg(p.bg_surface_hover)
                                                            })
                                                            .focus_visible(focus_ring(p))
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.hdr_actions_open = false;
                                                                    this.toggle_thread_flag(
                                                                        tid,
                                                                        Some(!is_pinned),
                                                                        None,
                                                                        None,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .on_key_down(cx.listener(
                                                                move |this,
                                                                      ev: &KeyDownEvent,
                                                                      _,
                                                                      cx| {
                                                                    if is_activate_key(ev) {
                                                                        this.hdr_actions_open =
                                                                            false;
                                                                        this.toggle_thread_flag(
                                                                            tid,
                                                                            Some(!is_pinned),
                                                                            None,
                                                                            None,
                                                                            cx,
                                                                        );
                                                                        cx.stop_propagation();
                                                                    }
                                                                },
                                                            ))
                                                            .child(icons::pin(13., p.fg_secondary))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(p.fg_primary)
                                                                    .child(if is_pinned {
                                                                        tr_text("Unpin")
                                                                    } else {
                                                                        tr_text("Pin")
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("hdr-act-mute")
                                                            .track_focus(&self.focus_for(
                                                                "hdr-act-mute",
                                                                cx,
                                                            ))
                                                            .cursor_pointer()
                                                            .px_2p5()
                                                            .py_1p5()
                                                            .rounded(px(6.))
                                                            .border_1()
                                                            .border_color(
                                                                gpui_kit::transparent_black(),
                                                            )
                                                            .hover(move |s| {
                                                                s.bg(p.bg_surface_hover)
                                                            })
                                                            .focus_visible(focus_ring(p))
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.hdr_actions_open = false;
                                                                    this.toggle_thread_flag(
                                                                        tid,
                                                                        None,
                                                                        Some(!is_muted),
                                                                        None,
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .on_key_down(cx.listener(
                                                                move |this,
                                                                      ev: &KeyDownEvent,
                                                                      _,
                                                                      cx| {
                                                                    if is_activate_key(ev) {
                                                                        this.hdr_actions_open =
                                                                            false;
                                                                        this.toggle_thread_flag(
                                                                            tid,
                                                                            None,
                                                                            Some(!is_muted),
                                                                            None,
                                                                            cx,
                                                                        );
                                                                        cx.stop_propagation();
                                                                    }
                                                                },
                                                            ))
                                                            .child(if is_muted {
                                                                icons::bell(13., p.fg_secondary)
                                                            } else {
                                                                icons::bell_off(13., p.fg_secondary)
                                                            })
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(p.fg_primary)
                                                                    .child(if is_muted {
                                                                        tr_text("Unmute")
                                                                    } else {
                                                                        tr_text("Mute")
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("hdr-act-arch")
                                                            .track_focus(&self.focus_for(
                                                                "hdr-act-arch",
                                                                cx,
                                                            ))
                                                            .cursor_pointer()
                                                            .px_2p5()
                                                            .py_1p5()
                                                            .rounded(px(6.))
                                                            .border_1()
                                                            .border_color(
                                                                gpui_kit::transparent_black(),
                                                            )
                                                            .hover(move |s| {
                                                                s.bg(p.bg_surface_hover)
                                                            })
                                                            .focus_visible(focus_ring(p))
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    this.hdr_actions_open = false;
                                                                    this.toggle_thread_flag(
                                                                        tid,
                                                                        None,
                                                                        None,
                                                                        Some(!is_archived),
                                                                        cx,
                                                                    );
                                                                },
                                                            ))
                                                            .on_key_down(cx.listener(
                                                                move |this,
                                                                      ev: &KeyDownEvent,
                                                                      _,
                                                                      cx| {
                                                                    if is_activate_key(ev) {
                                                                        this.hdr_actions_open =
                                                                            false;
                                                                        this.toggle_thread_flag(
                                                                            tid,
                                                                            None,
                                                                            None,
                                                                            Some(!is_archived),
                                                                            cx,
                                                                        );
                                                                        cx.stop_propagation();
                                                                    }
                                                                },
                                                            ))
                                                            .child(icons::archive(
                                                                13.,
                                                                p.fg_secondary,
                                                            ))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(p.fg_primary)
                                                                    .child(if is_archived {
                                                                        tr_text("Unarchive")
                                                                    } else {
                                                                        tr_text("Archive")
                                                                    }),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .my_0p5()
                                                            .w_full()
                                                            .h(px(1.))
                                                            .bg(p.border_hairline),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("hdr-act-del")
                                                            .track_focus(&self.focus_for(
                                                                "hdr-act-del",
                                                                cx,
                                                            ))
                                                            .cursor_pointer()
                                                            .px_2p5()
                                                            .py_1p5()
                                                            .rounded(px(6.))
                                                            .border_1()
                                                            .border_color(
                                                                gpui_kit::transparent_black(),
                                                            )
                                                            .hover(move |s| {
                                                                s.bg(p.bg_surface_hover)
                                                            })
                                                            .focus_visible(focus_ring(p))
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .on_click(cx.listener(
                                                                move |this, _, _, cx| {
                                                                    if this.confirm_delete_thread {
                                                                        this.hdr_actions_open =
                                                                            false;
                                                                        this.delete_active_thread(
                                                                            cx,
                                                                        );
                                                                    } else {
                                                                        this.confirm_delete_thread =
                                                                            true;
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            ))
                                                            .on_key_down(cx.listener(
                                                                move |this,
                                                                      ev: &KeyDownEvent,
                                                                      _,
                                                                      cx| {
                                                                    if is_activate_key(ev) {
                                                                        if this.confirm_delete_thread {
                                                                            this.hdr_actions_open =
                                                                                false;
                                                                            this.delete_active_thread(
                                                                                cx,
                                                                            );
                                                                        } else {
                                                                            this.confirm_delete_thread =
                                                                                true;
                                                                            cx.notify();
                                                                        }
                                                                        cx.stop_propagation();
                                                                    }
                                                                },
                                                            ))
                                                            .child(icons::trash(13., p.accent_red))
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .font_weight(if confirm_del {
                                                                        FontWeight::SEMIBOLD
                                                                    } else {
                                                                        FontWeight::NORMAL
                                                                    })
                                                                    .text_color(p.accent_red)
                                                                    .child(if confirm_del {
                                                                        tr_text("Confirm delete")
                                                                    } else {
                                                                        tr_text("Delete")
                                                                    }),
                                                            ),
                                                    ),
                                            )
                                            .with_priority(LAYER_POPOVER),
                                        )
                                    })
                            }),
                    )
            })
            // Message timeline with direct-child ScrollHandle (supports exact scroll_to_item for Ctrl+F!)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if this.msg_menu_id.is_some() {
                                this.msg_menu_id = None;
                                this.msg_menu_confirm_delete = false;
                                cx.notify();
                            }
                        }),
                    )
                    .child(
                        div()
                            .id("messages-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.messages_scroll)
                            .flex()
                            .flex_col()
                            .children({
                                let mut nodes = Vec::new();
                                // Child 0: top breathing room (prevents clipping first date pill)
                                nodes.push(div().w_full().h(px(18.)).flex_shrink_0().into_any_element());
                                let is_connected =
                                    matches!(self.connection, ConnectionState::Connected { .. });
                                let existing_client_ids: HashSet<&str> = self
                                    .messages
                                    .iter()
                                    .filter_map(|m| m.client_msg_id.as_deref())
                                    .collect();
                                let mut pending_reactions = Vec::new();
                                let mut pending_visible = Vec::new();
                                for q in pending_for_thread {
                                    if existing_client_ids.contains(q.client_msg_id.as_str()) {
                                        continue;
                                    }
                                    if q.attachment_paths.is_empty()
                                        && parse_sms_reaction(&q.body).is_some()
                                    {
                                        pending_reactions.push(Message {
                                            id: format!("pending-rx:{}", q.client_msg_id),
                                            thread_id: tid,
                                            client_msg_id: Some(q.client_msg_id.clone()),
                                            sender: String::new(),
                                            sender_name: None,
                                            body: q.body.clone(),
                                            timestamp_ms: q.created_at_ms,
                                            incoming: false,
                                            is_mms: false,
                                            status: MessageStatus::Sending,
                                            error_detail: None,
                                            attachments: vec![],
                                            subscription_id: q.subscription_id,
                                        });
                                    } else {
                                        pending_visible.push(q);
                                    }
                                }

                                let folded: Vec<FoldedMessage> = if pending_reactions.is_empty() {
                                    fold_reactions(&self.messages)
                                } else {
                                    let mut combined = self.messages.clone();
                                    combined.extend(pending_reactions);
                                    fold_reactions(&combined)
                                };
                                let mut prev_day = String::new();
                                let count = folded.len();
                                for i in 0..count {
                                    let item = &folded[i];
                                    let msg = &item.message;
                                    let day = format_date_header(msg.timestamp_ms);
                                    let day_changed = day != prev_day;
                                    if day_changed {
                                        prev_day = day.clone();
                                        nodes.push(
                                            div()
                                                .w_full()
                                                .px_6()
                                                .flex()
                                                .items_center()
                                                .gap_3()
                                                .py_3()
                                                .child(div().flex_1().h(px(1.)).bg(p.border_hairline))
                                                .child(
                                                    div()
                                                        .px_2p5()
                                                        .py_0p5()
                                                        .rounded(px(999.))
                                                        .bg(p.bg_surface)
                                                        .border_1()
                                                        .border_color(p.border_hairline)
                                                        .font_family(MONO_FONT_FAMILY)
                                                        .text_size(rems(11. / 16.))
                                                        .text_color(p.fg_muted)
                                                        .child(day),
                                                )
                                                .child(div().flex_1().h(px(1.)).bg(p.border_hairline))
                                                .into_any_element(),
                                        );
                                    }
                                    let grouped_prev = !day_changed
                                        && i > 0
                                        && same_burst(&folded[i - 1].message, msg, thread.is_group);
                                    let grouped_next = i + 1 < count
                                        && format_date_header(folded[i + 1].message.timestamp_ms)
                                            == prev_day
                                        && same_burst(msg, &folded[i + 1].message, thread.is_group);
                                    let show_footer = !grouped_next
                                        || (!msg.incoming
                                            && matches!(
                                                msg.status,
                                                MessageStatus::Failed | MessageStatus::Sending
                                            ));
                                    let top_gap = if i == 0 || day_changed {
                                        px(0.)
                                    } else if grouped_prev {
                                        px(4.)
                                    } else {
                                        px(14.)
                                    };
                                    nodes.push(
                                        self.render_bubble(
                                            msg,
                                            &item.reactions,
                                            thread.is_group,
                                            grouped_prev,
                                            grouped_next,
                                            show_footer,
                                            top_gap,
                                            p,
                                            cx,
                                        )
                                        .into_any_element(),
                                    );
                                }
                                for q in pending_visible {
                                    nodes.push(
                                        self.render_outbox_bubble(q, is_connected, p, cx)
                                            .into_any_element(),
                                    );
                                }
                                // Bottom breathing space
                                nodes.push(div().w_full().h(px(20.)).flex_shrink_0().into_any_element());
                                nodes
                            }),
                    )
                    .vertical_scrollbar(&self.messages_scroll)
                    // Floating Ctrl+F Find-in-Conversation overlay (0px layout shift on header & messages)
                    .when(self.thread_find_open, |el| {
                        let find_q = self.thread_find_input.read(cx).value().trim().to_string();
                        let total = self.thread_find_hits.len();
                        let count_label = if find_q.is_empty() {
                            String::new()
                        } else if total == 0 {
                            "0/0".to_string()
                        } else {
                            format!("{}/{}", self.thread_find_idx + 1, total)
                        };
                        el.child(
                            div()
                                .id("thread-find-floating")
                                .absolute()
                                .top(px(10.))
                                .right(px(22.))
                                .w(self.sp(380.))
                                .max_w(px(440.))
                                .px_2p5()
                                .py_1p5()
                                .rounded(px(10.))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_strong)
                                .shadow_md()
                                .occlude()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(icons::search(13., p.fg_muted).flex_shrink_0())
                                .child(
                                    div().flex_1().min_w_0().child(
                                        Input::new(&self.thread_find_input)
                                            .small()
                                            .h(self.sp(26.)),
                                    ),
                                )
                                .when(!count_label.is_empty(), |row| {
                                    row.child(
                                        div()
                                            .flex_shrink_0()
                                            .font_family(MONO_FONT_FAMILY)
                                            .text_xs()
                                            .text_color(if total == 0 {
                                                p.accent_red
                                            } else {
                                                p.fg_muted
                                            })
                                            .child(count_label),
                                    )
                                })
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .id("find-prev")
                                                .track_focus(&self.focus_for("find-prev", cx))
                                                .cursor_pointer()
                                                .size(px(24.))
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(gpui_kit::transparent_black())
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(move |s| s.bg(p.bg_surface_hover))
                                                .focus_visible(focus_ring(p))
                                                .tooltip(tip_string(tr_fmt(
                                                    "Older match ({} / Enter / ↑)",
                                                    &[&K_FIND_NEXT],
                                                )))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.step_thread_find(-1, Some(window), cx);
                                                }))
                                                .on_key_down(cx.listener(
                                                    |this, ev: &KeyDownEvent, window, cx| {
                                                        if is_activate_key(ev) {
                                                            this.step_thread_find(
                                                                -1,
                                                                Some(window),
                                                                cx,
                                                            );
                                                            cx.stop_propagation();
                                                        }
                                                    },
                                                ))
                                                .child(icons::chevron_up(
                                                    14.,
                                                    if total > 0 {
                                                        p.fg_secondary
                                                    } else {
                                                        p.fg_muted
                                                    },
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("find-next")
                                                .track_focus(&self.focus_for("find-next", cx))
                                                .cursor_pointer()
                                                .size(px(24.))
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(gpui_kit::transparent_black())
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(move |s| s.bg(p.bg_surface_hover))
                                                .focus_visible(focus_ring(p))
                                                .tooltip(tip_string(tr_fmt(
                                                    "Newer match ({} / Shift+Enter / ↓)",
                                                    &[&K_FIND_PREV],
                                                )))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.step_thread_find(1, Some(window), cx);
                                                }))
                                                .on_key_down(cx.listener(
                                                    |this, ev: &KeyDownEvent, window, cx| {
                                                        if is_activate_key(ev) {
                                                            this.step_thread_find(
                                                                1,
                                                                Some(window),
                                                                cx,
                                                            );
                                                            cx.stop_propagation();
                                                        }
                                                    },
                                                ))
                                                .child(icons::chevron_down(
                                                    14.,
                                                    if total > 0 {
                                                        p.fg_secondary
                                                    } else {
                                                        p.fg_muted
                                                    },
                                                )),
                                        )
                                        .child(
                                            div()
                                                .id("find-close")
                                                .track_focus(&self.focus_for("find-close", cx))
                                                .cursor_pointer()
                                                .size(px(24.))
                                                .rounded(px(6.))
                                                .border_1()
                                                .border_color(gpui_kit::transparent_black())
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .hover(move |s| s.bg(p.bg_surface_hover))
                                                .focus_visible(focus_ring(p))
                                                .tooltip(tip(tr_text("Close (Esc)")))
                                                .on_click(cx.listener(|this, _, window, cx| {
                                                    this.close_thread_find(Some(window), cx);
                                                }))
                                                .on_key_down(cx.listener(
                                                    |this, ev: &KeyDownEvent, window, cx| {
                                                        if is_activate_key(ev) {
                                                            this.close_thread_find(
                                                                Some(window),
                                                                cx,
                                                            );
                                                            cx.stop_propagation();
                                                        }
                                                    },
                                                ))
                                                .child(icons::x(13., p.fg_muted)),
                                        ),
                                ),
                        )
                    })
                    // Floating "Jump to latest" pill when scrolled up or viewing older history
                    .when(show_jump_bottom, |el| {
                        el.child(
                            div()
                                .id("jump-bottom-pill")
                                .track_focus(&self.focus_for("jump-bottom-pill", cx))
                                .absolute()
                                .bottom(px(14.))
                                .right(px(22.))
                                .occlude()
                                .cursor_pointer()
                                .px_3()
                                .py_1p5()
                                .rounded(px(999.))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_strong)
                                .hover(move |s| s.bg(p.bg_surface_hover))
                                .focus_visible(focus_ring(p))
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.fg_primary)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.anchored_msg_id = None;
                                    this.highlighted_msg_id = None;
                                    if this.history_has_newer {
                                        this.history_has_newer = false;
                                        this.reload_from_store(true, cx);
                                    } else {
                                        this.request_scroll_to_bottom();
                                        cx.notify();
                                    }
                                }))
                                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                    if is_activate_key(ev) {
                                        this.anchored_msg_id = None;
                                        this.highlighted_msg_id = None;
                                        if this.history_has_newer {
                                            this.history_has_newer = false;
                                            this.reload_from_store(true, cx);
                                        } else {
                                            this.request_scroll_to_bottom();
                                            cx.notify();
                                        }
                                        cx.stop_propagation();
                                    }
                                }))
                                .child(tr_text("↓ Jump to latest")),
                        )
                    }),
            )
            // Unified Composer (inline image preview strip inside the input box + attach/text/send)
            .child(
                div()
                    .occlude()
                    .px_4()
                    .py_2p5()
                    .border_t_1()
                    .border_color(p.border_hairline)
                    .bg(p.bg_sidebar)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .rounded(px(12.))
                            .bg(p.bg_composer)
                            .border_1()
                            .border_color(p.border_hairline)
                            .px_1p5()
                            .py_1()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .when(has_staged, |el| {
                                el.child(
                                    div()
                                        .px_1()
                                        .pt_1()
                                        .pb_0p5()
                                        .flex()
                                        .flex_wrap()
                                        .items_center()
                                        .gap_2()
                                        .children(staged_for_thread.iter().map(|att| {
                                            let att_id = att.id.clone();
                                            let name = att.filename.clone();
                                            let is_img = att.mime_type.starts_with("image/");
                                            let thumb_path =
                                                self.draft_attachment_paths.get(&att.id).cloned();

                                            if is_img {
                                                let dims = thumb_path
                                                    .as_ref()
                                                    .and_then(|tp| self.image_dims.get(tp).copied());
                                                let (tw, th) = dims
                                                    .map(|d| fit_image_box(d, 132., 76.))
                                                    .unwrap_or((76., 76.));
                                                let tw = tw.max(54.);
                                                let th = th.max(54.);
                                                let preview_opt = thumb_path.clone();
                                                let copy_opt = thumb_path.clone();
                                                let draft_cp_key = format!("draft-img-{att_id}");
                                                let draft_copied = self.is_copied(&draft_cp_key);
                                                let id_rm = att_id.clone();
                                                div()
                                                    .id(SharedString::from(draft_cp_key.clone()))
                                                    .relative()
                                                    .w(px(tw))
                                                    .h(px(th))
                                                    .rounded(px(8.))
                                                    .overflow_hidden()
                                                    .bg(p.bg_surface)
                                                    .border_1()
                                                    .border_color(if draft_copied {
                                                        p.accent_green
                                                    } else {
                                                        p.border_strong
                                                    })
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(ref tp) = preview_opt {
                                                            this.lightbox_path = Some(tp.clone());
                                                            cx.notify();
                                                        }
                                                    }))
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        cx.listener(move |this, _, _, cx| {
                                                            if let Some(ref tp) = copy_opt {
                                                                this.copy_image(
                                                                    tp.clone(),
                                                                    draft_cp_key.clone(),
                                                                    cx,
                                                                );
                                                                cx.stop_propagation();
                                                            }
                                                        }),
                                                    )
                                                    .when_some(thumb_path, |tile, tp| {
                                                        tile.child(
                                                            img(tp)
                                                                .w(px(tw))
                                                                .h(px(th))
                                                                .object_fit(ObjectFit::Cover),
                                                        )
                                                    })
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "draft-rm-{att_id}"
                                                            )))
                                                            .absolute()
                                                            .top(px(4.))
                                                            .right(px(4.))
                                                            .size(px(20.))
                                                            .rounded(px(999.))
                                                            .bg(rgba(0x000000B8))
                                                            .border_1()
                                                            .border_color(rgba(0xFFFFFF44))
                                                            .cursor_pointer()
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .text_xs()
                                                            .text_color(rgb(0xFFFFFF))
                                                            .hover(|s| s.bg(rgba(0xDC2626E6)))
                                                            .tooltip(tip(tr_text("Remove photo")))
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, ev: &ClickEvent, _, cx| {
                                                                    if !ev.standard_click() {
                                                                        return;
                                                                    }
                                                                    cx.stop_propagation();
                                                                    this.check_timeline_resize = true;
                                                                    let id_rm = id_rm.clone();
                                                                    let engine =
                                                                        this.engine.clone();
                                                                    this.rt.spawn(async move {
                                                                        let _ = engine
                                                                            .remove_local_draft_attachment(
                                                                                tid, id_rm,
                                                                            )
                                                                            .await;
                                                                    });
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child("×"),
                                                    )
                                                    .into_any_element()
                                            } else {
                                                let id_rm = att_id.clone();
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "att-chip-{att_id}"
                                                    )))
                                                    .px_2p5()
                                                    .py_1()
                                                    .rounded(px(8.))
                                                    .bg(p.bg_surface)
                                                    .border_1()
                                                    .border_color(p.border_strong)
                                                    .flex()
                                                    .items_center()
                                                    .gap_2()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(p.fg_primary)
                                                            .max_w(px(160.))
                                                            .truncate()
                                                            .child(name),
                                                    )
                                                    .child(
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "att-rm-{att_id}"
                                                            )))
                                                            .cursor_pointer()
                                                            .px_1()
                                                            .text_xs()
                                                            .text_color(p.fg_muted)
                                                            .hover(move |s| {
                                                                s.text_color(p.accent_red)
                                                            })
                                                            .on_mouse_down(
                                                                MouseButton::Left,
                                                                |_, _, cx| cx.stop_propagation(),
                                                            )
                                                            .on_click(cx.listener(
                                                                move |this, ev: &ClickEvent, _, cx| {
                                                                    if !ev.standard_click() {
                                                                        return;
                                                                    }
                                                                    cx.stop_propagation();
                                                                    this.check_timeline_resize = true;
                                                                    let id_rm = id_rm.clone();
                                                                    let engine =
                                                                        this.engine.clone();
                                                                    this.rt.spawn(async move {
                                                                        let _ = engine
                                                                            .remove_local_draft_attachment(
                                                                                tid, id_rm,
                                                                            )
                                                                            .await;
                                                                    });
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child("×"),
                                                    )
                                                    .into_any_element()
                                            }
                                        })),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .id("attach-btn")
                                            .track_focus(&self.focus_for("attach-btn", cx))
                                            .cursor_pointer()
                                            .size(self.sp(30.))
                                            .flex_shrink_0()
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(gpui_kit::transparent_black())
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .hover(move |s| s.bg(p.bg_surface_hover))
                                            .focus_visible(focus_ring(p))
                                            .tooltip(tip_string(tr_fmt(
                                                "Attach photo or file ({})",
                                                &[&K_ATTACH],
                                            )))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.pick_attachment(window, cx);
                                            }))
                                            .on_key_down(cx.listener(
                                                |this, ev: &KeyDownEvent, window, cx| {
                                                    if is_activate_key(ev) {
                                                        this.pick_attachment(window, cx);
                                                        cx.stop_propagation();
                                                    }
                                                },
                                            ))
                                            .child(icons::plus(15. * self.ui_scale, p.fg_secondary)),
                                    )
                                    .child(
                                        div().flex_1().min_w_0().cursor_text().child(
                                            Textarea::new(&self.composer_input)
                                                .appearance(false)
                                                .small()
                                                .on_paste(move |item, _window, cx| {
                                                    let mut consumed = false;
                                                    let _ = weak_for_paste.update(cx, |this, cx| {
                                                        consumed =
                                                            this.handle_composer_paste(item, cx);
                                                    });
                                                    consumed
                                                }),
                                        ),
                                    )
                                    .child(
                                        div()
                                            .id("send-btn")
                                            .track_focus(&self.focus_for("send-btn", cx))
                                            .cursor_pointer()
                                            .size(self.sp(30.))
                                            .flex_shrink_0()
                                            .rounded(px(8.))
                                            .border_1()
                                            .border_color(gpui_kit::transparent_black())
                                            .bg(if draft_len > 0 || has_staged {
                                                p.accent_blue
                                            } else {
                                                p.bg_surface
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .focus_visible(move |s| {
                                                if draft_len > 0 || has_staged {
                                                    s.border_color(p.fg_primary)
                                                } else {
                                                    s.border_color(p.accent_blue)
                                                        .bg(p.bg_surface_hover)
                                                }
                                            })
                                            .tooltip(tip(tr_text("Send message (Enter)")))
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.send_current_draft(window, cx);
                                            }))
                                            .on_key_down(cx.listener(
                                                |this, ev: &KeyDownEvent, window, cx| {
                                                    if is_activate_key(ev) {
                                                        this.send_current_draft(window, cx);
                                                        cx.stop_propagation();
                                                    }
                                                },
                                            ))
                                            .child(icons::send(
                                                14. * self.ui_scale,
                                                if draft_len > 0 || has_staged {
                                                    Hsla::from(rgb(0xFFFFFF))
                                                } else {
                                                    p.fg_muted
                                                },
                                            )),
                                    ),
                            ),
                    )
                    .when_some(seg_hint, |el, hint| {
                        el.child(
                            div()
                                .px_1()
                                .flex()
                                .justify_end()
                                .font_family(MONO_FONT_FAMILY)
                                .text_size(rems(10.5 / 16.))
                                .text_color(p.fg_muted)
                                .child(hint),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_outbox_bubble(
        &self,
        q: &OutboxEntry,
        is_connected: bool,
        p: PostPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_failed = q.state == "failed";
        let cid = q.client_msg_id.clone();

        let mut bubble = div()
            .max_w(px(540.))
            .px_3p5()
            .py_2()
            .rounded_tl(px(12.))
            .rounded_tr(px(12.))
            .rounded_br(px(2.))
            .rounded_bl(px(12.))
            .bg(p.bg_bubble_out)
            .border_1()
            .border_color(if is_failed {
                p.accent_red
            } else {
                p.border_bubble_out
            })
            .flex()
            .flex_col()
            .gap_2();

        for (idx, raw_path) in q.attachment_paths.iter().enumerate() {
            let path = PathBuf::from(raw_path);
            if is_image_path(&path) {
                let preview_path = path.clone();
                let dims = self.image_dims.get(&path).copied();
                let mut img_box = div()
                    .id(SharedString::from(format!("outbox-img-{cid}-{idx}")))
                    .cursor_pointer()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(p.bg_canvas)
                    .border_1()
                    .border_color(p.border_hairline)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.lightbox_path = Some(preview_path.clone());
                        cx.notify();
                    }));
                if let Some((dw, dh)) = dims.map(|d| fit_image_box(d, 320., 260.)) {
                    img_box = img_box
                        .w(px(dw))
                        .h(px(dh))
                        .child(img(path).w(px(dw)).h(px(dh)).object_fit(ObjectFit::Cover));
                } else {
                    img_box = img_box.child(
                        img(path)
                            .max_w(px(320.))
                            .max_h(px(260.))
                            .object_fit(ObjectFit::Contain),
                    );
                }
                bubble = bubble.child(img_box);
            } else {
                let label = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(tr_text("Attachment"))
                    .to_string();
                bubble = bubble.child(
                    div()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .bg(p.bg_canvas)
                        .border_1()
                        .border_color(p.border_strong)
                        .text_xs()
                        .font_family(MONO_FONT_FAMILY)
                        .text_color(p.fg_primary)
                        .child(label),
                );
            }
        }

        if !q.body.is_empty() {
            let overlays_clear = !self.has_modal() && self.lightbox_path.is_none();
            bubble = bubble.child(
                div()
                    .min_w_0()
                    .text_sm()
                    .line_height(relative(1.45))
                    .text_color(p.fg_bubble_out)
                    .child(selectable_message_html(
                        SharedString::from(format!("outbox-body-{cid}")),
                        &q.body,
                        &[],
                        p.fg_bubble_out,
                        p.accent_amber,
                        p,
                        self.dark_mode,
                        overlays_clear,
                    )),
            );
        }

        let cancel_id = cid.clone();
        let retry_id = cid.clone();
        let footer = if is_failed {
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .child(
                    div()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(rems(10.5 / 16.))
                        .text_color(p.accent_red)
                        .child(tr_fmt("{} · Failed", &[&format_clock(q.created_at_ms)])),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("retry-q-{retry_id}")))
                        .cursor_pointer()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(rems(10.5 / 16.))
                        .text_color(p.accent_blue)
                        .hover(move |s| s.underline())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let engine = this.engine.clone();
                            let id = retry_id.clone();
                            this.rt.spawn(async move {
                                let _ = engine.retry_outbox_entry(id).await;
                            });
                            cx.notify();
                        }))
                        .child(tr_text("Retry")),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("cancel-q-{cancel_id}")))
                        .cursor_pointer()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(rems(10.5 / 16.))
                        .text_color(p.fg_muted)
                        .hover(move |s| s.text_color(p.accent_red))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.engine.store().remove_outbox(&cancel_id);
                            this.reload_from_store(false, cx);
                            cx.notify();
                        }))
                        .child(tr_text("Dismiss")),
                )
        } else if is_connected {
            div()
                .font_family(MONO_FONT_FAMILY)
                .text_size(rems(10.5 / 16.))
                .text_color(p.fg_muted)
                .child(tr_fmt("{} · Sending…", &[&format_clock(q.created_at_ms)]))
        } else {
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .child(
                    div()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(rems(10.5 / 16.))
                        .text_color(p.accent_amber)
                        .child(tr_text("Queued · will send when connected")),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("cancel-q-{cancel_id}")))
                        .cursor_pointer()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(rems(10.5 / 16.))
                        .text_color(p.fg_muted)
                        .hover(move |s| s.text_color(p.accent_red))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let _ = this.engine.store().remove_outbox(&cancel_id);
                            this.reload_from_store(false, cx);
                            cx.notify();
                        }))
                        .child(tr_text("Cancel")),
                )
        };

        div()
            .w_full()
            .px_6()
            .pt(px(10.))
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(bubble)
            .child(div().px_1().child(footer))
    }

    #[allow(clippy::too_many_arguments)]
    fn render_bubble(
        &self,
        msg: &Message,
        reactions: &[ReactionChip],
        is_group: bool,
        grouped_prev: bool,
        grouped_next: bool,
        show_footer: bool,
        top_gap: Pixels,
        p: PostPalette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let align_end = !msg.incoming;
        let msg_id = msg.id.clone();
        let overlays_clear = !self.has_modal() && self.lightbox_path.is_none();
        let is_menu_open = overlays_clear && self.msg_menu_id.as_deref() == Some(msg_id.as_str());
        let is_highlighted = self.highlighted_msg_id.as_deref() == Some(msg_id.as_str());
        let hl_alpha = if is_highlighted {
            self.highlight_alpha.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let status_text = if msg.incoming {
            format_clock(msg.timestamp_ms)
        } else {
            let mark = match msg.status {
                MessageStatus::Sending => tr_text(" · Sending…"),
                MessageStatus::Sent => " · ✓",
                MessageStatus::Delivered => " · ✓✓",
                MessageStatus::Failed => tr_text(" · Failed"),
                MessageStatus::Received => "",
            };
            format!("{}{mark}", format_clock(msg.timestamp_ms))
        };

        // Exact Still bubble corner geometry: 12px outer, 4px inner burst seams, 2px tail on last outgoing
        let (tl, tr, br, bl) = if align_end {
            (
                px(12.),
                if grouped_prev { px(4.) } else { px(12.) },
                if grouped_next {
                    px(4.)
                } else if grouped_prev {
                    px(12.)
                } else {
                    px(2.)
                },
                px(12.),
            )
        } else {
            (
                if grouped_prev { px(4.) } else { px(12.) },
                px(12.),
                px(12.),
                if grouped_next { px(4.) } else { px(12.) },
            )
        };

        let mut bubble = div()
            .max_w(px(540.))
            .px_3p5()
            .py_2()
            .rounded_tl(tl)
            .rounded_tr(tr)
            .rounded_br(br)
            .rounded_bl(bl)
            .bg(if msg.incoming {
                p.bg_bubble_in
            } else {
                p.bg_bubble_out
            })
            .border_1()
            .border_color(if is_highlighted {
                let base = if msg.incoming {
                    p.border_bubble_in
                } else {
                    p.border_bubble_out
                };
                base.blend(p.accent_amber.alpha(hl_alpha))
            } else if msg.incoming {
                p.border_bubble_in
            } else {
                p.border_bubble_out
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let mid = msg_id.clone();
                    move |this, _, _, cx| {
                        this.msg_menu_id = Some(mid.clone());
                        this.msg_menu_confirm_delete = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .flex()
            .flex_col()
            .gap_2();

        let mut first_cached_image: Option<PathBuf> = None;
        for att in &msg.attachments {
            let pid = att.part_id.clone();
            let cached = self.cached_attachments.get(&pid).cloned();
            let label = att
                .filename
                .clone()
                .unwrap_or_else(|| att.mime_type.clone());
            if let Some(ref path) = cached {
                if att.mime_type.starts_with("image/") {
                    if first_cached_image.is_none() {
                        first_cached_image = Some(path.clone());
                    }
                    let preview_path = path.clone();
                    let mid_for_rclick = msg_id.clone();
                    let dims = self.image_dims.get(path).copied();
                    let mut img_box = div()
                        .id(SharedString::from(format!("img-{pid}")))
                        .cursor_pointer()
                        .rounded(px(8.))
                        .overflow_hidden()
                        .bg(p.bg_canvas)
                        .border_1()
                        .border_color(p.border_hairline)
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, _, _, cx| {
                                this.msg_menu_id = Some(mid_for_rclick.clone());
                                this.msg_menu_confirm_delete = false;
                                this.thread_menu_id = None;
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.lightbox_path = Some(preview_path.clone());
                            cx.notify();
                        }));
                    if let Some((dw, dh)) = dims.map(|d| fit_image_box(d, 320., 260.)) {
                        img_box = img_box
                            .w(px(dw))
                            .h(px(dh))
                            .child(img(path.clone()).w(px(dw)).h(px(dh)).object_fit(ObjectFit::Cover));
                    } else {
                        img_box = img_box.child(
                            img(path.clone())
                                .max_w(px(320.))
                                .max_h(px(260.))
                                .object_fit(ObjectFit::Contain),
                        );
                    }
                    bubble = bubble.child(img_box);
                    continue;
                }
            }
            let loading = self.in_flight_attachments.contains(&pid);
            if att.mime_type.starts_with("image/") && loading {
                bubble = bubble.child(
                    div()
                        .w(px(220.))
                        .h(px(140.))
                        .rounded(px(8.))
                        .bg(p.bg_canvas)
                        .border_1()
                        .border_color(p.border_hairline)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_xs()
                        .text_color(p.fg_muted)
                        .child(tr_text("Loading photo…")),
                );
                continue;
            }
            let is_cached = cached.is_some();
            let cached_for_reveal = cached.clone();
            let att_for_click = att.clone();
            let att_for_reveal = att.clone();
            let size_label = if att.size_bytes >= 1024 * 1024 {
                format!("{:.1} MB", att.size_bytes as f64 / (1024.0 * 1024.0))
            } else {
                format!("{} KB", (att.size_bytes / 1024).max(1))
            };
            bubble = bubble.child(
                div()
                    .id(SharedString::from(format!("att-dl-{pid}")))
                    .cursor_pointer()
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .bg(p.bg_canvas)
                    .border_1()
                    .border_color(p.border_strong)
                    .hover(move |s| s.bg(p.bg_surface_hover))
                    .text_xs()
                    .font_family(MONO_FONT_FAMILY)
                    .text_color(p.fg_primary)
                    .tooltip(tip_string(if is_cached {
                        tr_fmt("Open {} · Right-click to show in folder", &[&label])
                    } else {
                        tr_fmt("Download and open {}", &[&label])
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.open_attachment(att_for_click.clone(), cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(ref p) = cached_for_reveal {
                                let resolved = this
                                    .engine
                                    .store()
                                    .ensure_attachment_extension(
                                        &att_for_reveal.part_id,
                                        att_for_reveal.filename.as_deref(),
                                        &att_for_reveal.mime_type,
                                    )
                                    .ok()
                                    .flatten()
                                    .unwrap_or_else(|| p.clone());
                                let _ = reveal_file_in_folder(&resolved);
                                cx.stop_propagation();
                            }
                        }),
                    )
                    .child(if loading {
                        tr_fmt("Downloading {}…", &[&label])
                    } else if is_cached {
                        format!("↗ {label} · {size_label}")
                    } else {
                        format!("⬇ {label} · {size_label}")
                    }),
            );
        }

        if !msg.body.is_empty() {
            let text_fg = if msg.incoming {
                p.fg_primary
            } else {
                p.fg_bubble_out
            };
            let (match_ranges, match_color) = if self.thread_find_open {
                let q = self.thread_find_input.read(cx).value().trim().to_string();
                if !q.is_empty() {
                    (find_match_ranges(&msg.body, &q), p.accent_amber)
                } else {
                    (Vec::new(), p.accent_amber)
                }
            } else if is_highlighted && hl_alpha > 0.005 {
                if let Some(ref q) = self.highlight_query {
                    (
                        find_multi_token_ranges(&msg.body, q),
                        text_fg.blend(p.accent_amber.alpha(hl_alpha)),
                    )
                } else {
                    (Vec::new(), p.accent_amber)
                }
            } else {
                (Vec::new(), p.accent_amber)
            };

            let body_el = selectable_message_html(
                SharedString::from(format!("msg-txt-{msg_id}")),
                &msg.body,
                &match_ranges,
                text_fg,
                match_color,
                p,
                self.dark_mode,
                overlays_clear,
            );

            bubble = bubble.child(
                div()
                    .min_w_0()
                    .text_sm()
                    .line_height(relative(1.45))
                    .text_color(text_fg)
                    .child(body_el),
            );
        }

        let row_group = SharedString::from(format!("msg-grp-{msg_id}"));
        let menu_toggle_id = msg_id.clone();
        let copy_body = msg.body.clone();
        let react_body = msg.body.clone();
        let react_is_media = !msg.attachments.is_empty();
        let delete_id = msg_id.clone();
        let confirm_del = is_menu_open && self.msg_menu_confirm_delete;
        let my_reactions: Vec<String> = reactions
            .iter()
            .filter(|r| r.reacted_by_me)
            .map(|r| r.emoji.clone())
            .collect();

        let msg_copied_key = format!("msg-cp-{msg_id}");
        let msg_copied = self.is_copied(&msg_copied_key);

        let more_trigger = div()
            .id(SharedString::from(format!("msg-more-{msg_id}")))
            .cursor_pointer()
            .size(px(24.))
            .flex_shrink_0()
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .opacity(if is_menu_open || msg_copied { 1.0 } else { 0.0 })
            .when(overlays_clear, |el| {
                el.group_hover(row_group.clone(), |s| s.opacity(1.0))
            })
            .when(is_menu_open, |el| el.bg(p.bg_surface_selected))
            .hover(move |s| s.bg(p.bg_surface_hover))
            .tooltip(tip(if msg_copied {
                tr_text("Copied")
            } else {
                tr_text("Message actions")
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.msg_menu_id.as_deref() == Some(menu_toggle_id.as_str()) {
                    this.msg_menu_id = None;
                    this.msg_menu_confirm_delete = false;
                } else {
                    this.msg_menu_id = Some(menu_toggle_id.clone());
                    this.msg_menu_confirm_delete = false;
                }
                cx.notify();
            }))
            .child(if msg_copied {
                icons::check(14., p.accent_green)
            } else {
                icons::ellipsis(14., p.fg_muted)
            });

        let mut bubble_row = div().relative().flex().items_center().gap_1p5();
        if align_end {
            bubble_row = bubble_row.child(more_trigger).child(bubble);
        } else {
            bubble_row = bubble_row.child(bubble).child(more_trigger);
        }
        let bubble_row = bubble_row
            .when(is_menu_open, |el| {
                el.child(
                    deferred(
                        div()
                            .id(SharedString::from(format!("msg-pop-{msg_id}")))
                            .absolute()
                            .top(px(28.))
                            .when(align_end, |m| m.right(px(0.)))
                            .when(!align_end, |m| m.left(px(0.)))
                            .w(px(228.))
                            .p_1p5()
                            .rounded(px(10.))
                            .bg(p.bg_surface)
                            .border_1()
                            .border_color(p.border_strong)
                            .flex()
                            .flex_col()
                            .gap_1()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .px_0p5()
                                    .py_0p5()
                                    .children(QUICK_REACTIONS.iter().enumerate().map(|(ei, &emoji)| {
                                        let active = my_reactions.iter().any(|e| e == emoji);
                                        let body_for_rx = react_body.clone();
                                        div()
                                            .id(SharedString::from(format!("rx-{msg_id}-{ei}")))
                                            .cursor_pointer()
                                            .size(px(28.))
                                            .rounded(px(6.))
                                            .bg(if active {
                                                p.bg_bubble_out
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .border_1()
                                            .border_color(if active {
                                                p.accent_blue
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .hover(move |s| s.bg(p.bg_surface_hover))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .font_family("Segoe UI Emoji")
                                            .text_sm()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.send_reaction(
                                                    body_for_rx.clone(),
                                                    react_is_media,
                                                    emoji,
                                                    active,
                                                    cx,
                                                );
                                            }))
                                            .child(emoji)
                                    })),
                            )
                            .child(div().w_full().h(px(1.)).bg(p.border_hairline))
                            .when_some(first_cached_image.clone(), |m, img_p| {
                                m.child(
                                    div()
                                        .id(SharedString::from(format!("pop-cpimg-{msg_id}")))
                                        .cursor_pointer()
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(6.))
                                        .hover(move |s| s.bg(p.bg_surface_hover))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener({
                                            let cp_key = msg_copied_key.clone();
                                            move |this, _, _, cx| {
                                                this.msg_menu_id = None;
                                                this.copy_image(
                                                    img_p.clone(),
                                                    cp_key.clone(),
                                                    cx,
                                                );
                                            }
                                        }))
                                        .child(icons::copy(13., p.fg_secondary))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.fg_primary)
                                                .child(tr_text("Copy image")),
                                        ),
                                )
                            })
                            .when(!copy_body.is_empty(), |m| {
                                let body_for_click = copy_body.clone();
                                m.child(
                                    div()
                                        .id(SharedString::from(format!("pop-cp-{msg_id}")))
                                        .cursor_pointer()
                                        .px_2p5()
                                        .py_1p5()
                                        .rounded(px(6.))
                                        .hover(move |s| s.bg(p.bg_surface_hover))
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .on_click(cx.listener({
                                            let cp_key = msg_copied_key.clone();
                                            move |this, _, _, cx| {
                                                this.msg_menu_id = None;
                                                this.copy_text(
                                                    body_for_click.clone(),
                                                    cp_key.clone(),
                                                    cx,
                                                );
                                            }
                                        }))
                                        .child(icons::copy(13., p.fg_secondary))
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(p.fg_primary)
                                                .child(tr_text("Copy text")),
                                        ),
                                )
                            })
                            .child(
                                div()
                                    .id(SharedString::from(format!("pop-del-{msg_id}")))
                                    .cursor_pointer()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded(px(6.))
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.msg_menu_confirm_delete {
                                            this.delete_message(delete_id.clone(), cx);
                                        } else {
                                            this.msg_menu_confirm_delete = true;
                                            cx.notify();
                                        }
                                    }))
                                    .child(icons::trash(13., p.accent_red))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(if confirm_del {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .text_color(p.accent_red)
                                            .child(if confirm_del {
                                                tr_text("Confirm delete")
                                            } else {
                                                tr_text("Delete")
                                            }),
                                    ),
                            ),
                    )
                    .with_priority(LAYER_POPOVER),
                )
            });

        div()
            .id(SharedString::from(format!("msg-row-{msg_id}")))
            .group(row_group)
            .relative()
            .w_full()
            .px_6()
            .pt(top_gap)
            .when(is_highlighted && hl_alpha > 0.005, |el| {
                let tint_max = if self.dark_mode { 0.14 } else { 0.11 };
                el.bg(p.accent_amber.alpha(tint_max * hl_alpha))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(top_gap)
                            .bottom_0()
                            .w(px(3.))
                            .bg(p.accent_amber.alpha(hl_alpha)),
                    )
            })
            .flex()
            .flex_col()
            .when(align_end, |el| el.items_end())
            .when(!align_end, |el| el.items_start())
            .gap_1()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let mid = msg_id.clone();
                    move |this, _, _, cx| {
                        this.msg_menu_id = Some(mid.clone());
                        this.msg_menu_confirm_delete = false;
                        this.thread_menu_id = None;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }),
            )
            .when(is_group && msg.incoming && !grouped_prev, |el| {
                let sender_label = msg
                    .sender_name
                    .clone()
                    .unwrap_or_else(|| msg.sender.clone());
                el.child(
                    div()
                        .px_1()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.fg_secondary)
                        .child(selectable_plain(
                            SharedString::from(format!("msg-snd-{msg_id}")),
                            &sender_label,
                        )),
                )
            })
            .child(bubble_row)
            .when(!reactions.is_empty(), |el| {
                let chip_body = msg.body.clone();
                let chip_is_media = !msg.attachments.is_empty();
                let peer_fallback = self
                    .selected_thread_id
                    .and_then(|tid| self.threads.iter().find(|t| t.id == tid))
                    .filter(|t| !t.is_group)
                    .map(|t| t.display_name.clone());
                el.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .px_1()
                        .children(reactions.iter().enumerate().map(|(ri, chip)| {
                            let emoji = chip.emoji.clone();
                            let by_me = chip.reacted_by_me;
                            let b = chip_body.clone();
                            let label = if chip.count > 1 {
                                format!("{} {}", chip.emoji, chip.count)
                            } else {
                                chip.emoji.clone()
                            };
                            let names: Vec<String> = chip
                                .senders
                                .iter()
                                .map(|s| {
                                    if s == "You" {
                                        tr_text("You").to_string()
                                    } else {
                                        let resolved = self.resolve_contact_name(s);
                                        if resolved == *s {
                                            peer_fallback.clone().unwrap_or(resolved)
                                        } else {
                                            resolved
                                        }
                                    }
                                })
                                .collect();
                            let who = if names.is_empty() {
                                if by_me {
                                    tr_text("You").to_string()
                                } else {
                                    peer_fallback
                                        .clone()
                                        .unwrap_or_else(|| tr_text("Someone").to_string())
                                }
                            } else {
                                names.join(", ")
                            };
                            let tip_text = if by_me {
                                format!("{} {}", chip.emoji, who)
                            } else {
                                tr_fmt("{} {} · Click to also react", &[&chip.emoji, &who])
                            };
                            div()
                                .id(SharedString::from(format!("rchip-{msg_id}-{ri}")))
                                .when(!by_me, |el| el.cursor_pointer())
                                .px_2()
                                .py_0p5()
                                .rounded(px(999.))
                                .bg(if by_me { p.bg_bubble_out } else { p.bg_surface })
                                .border_1()
                                .border_color(if by_me {
                                    p.border_bubble_out
                                } else {
                                    p.border_hairline
                                })
                                .when(!by_me, |el| el.hover(move |s| s.border_color(p.border_strong)))
                                .tooltip(tip_string(tip_text))
                                .font_family("Segoe UI Emoji")
                                .text_xs()
                                .text_color(p.fg_primary)
                                .when(!by_me, |el| {
                                    el.on_click(cx.listener(move |this, _, _, cx| {
                                        this.send_reaction(b.clone(), chip_is_media, &emoji, false, cx);
                                    }))
                                })
                                .child(label)
                        })),
                )
            })
            .when(show_footer, |el| {
                el.child(
                    div()
                        .px_1()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(rems(10.5 / 16.))
                        .text_color(if msg.status == MessageStatus::Failed {
                            p.accent_red
                        } else {
                            p.fg_muted
                        })
                        .child(selectable_plain(
                            SharedString::from(format!("msg-ft-{msg_id}")),
                            &status_text,
                        )),
                )
            })
    }

    fn render_new_message_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette();
        let q = self
            .new_recipient_input
            .read(cx)
            .value()
            .trim()
            .to_lowercase();
        let matches = self.matching_compose_contacts(cx);
        let active_contact_idx = self.new_contact_idx.min(matches.len().saturating_sub(1));
        let existing_thread = self
            .find_existing_thread_for_recipients(&self.new_recipients)
            .cloned();
        let has_recipients = !self.new_recipients.is_empty();
        let can_send = !self.new_msg_input.read(cx).value().trim().is_empty()
            && (has_recipients || !q.is_empty());
        let recipient_summary = if self.new_recipients.is_empty() {
            None
        } else {
            let names: Vec<String> = self
                .new_recipients
                .iter()
                .map(|r| self.resolve_contact_name(r))
                .collect();
            Some(names.join(", "))
        };

        div()
            .flex_1()
            .flex()
            .flex_col()
            .h_full()
            .min_w_0()
            .bg(p.bg_canvas)
            // Header (exact same height as sidebar & thread headers)
            .child(
                div()
                    .h(self.sp(46.))
                    .flex_shrink_0()
                    .px_5()
                    .border_b_1()
                    .border_color(p.border_hairline)
                    .bg(p.bg_sidebar)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.fg_primary)
                                    .child(tr_text("New message")),
                            )
                            .when(self.new_recipients.len() > 1, |el| {
                                el.child(
                                    div()
                                        .text_xs()
                                        .text_color(p.fg_muted)
                                        .child(tr_fmt(
                                            "· Group MMS ({})",
                                            &[&self.new_recipients.len()],
                                        )),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("cancel-compose")
                            .track_focus(&self.focus_for("cancel-compose", cx))
                            .cursor_pointer()
                            .size(px(28.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(gpui_kit::transparent_black())
                            .flex()
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(p.bg_surface_hover))
                            .focus_visible(focus_ring(p))
                            .tooltip(tip(tr_text("Cancel (Esc)")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.composing_new = false;
                                cx.notify();
                            }))
                            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                if is_activate_key(ev) {
                                    this.composing_new = false;
                                    cx.notify();
                                    cx.stop_propagation();
                                }
                            }))
                            .child(icons::x(14., p.fg_muted)),
                    ),
            )
            // Inline To: recipient chip bar
            .child(
                div()
                    .px_5()
                    .py_2p5()
                    .border_b_1()
                    .border_color(p.border_hairline)
                    .bg(p.bg_surface)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.fg_muted)
                            .child(tr_text("To:")),
                    )
                    .children(self.new_recipients.iter().enumerate().map(|(idx, r)| {
                        let label = self.resolve_contact_name(r);
                        div()
                            .id(SharedString::from(format!("rcpt-{idx}")))
                            .px_2p5()
                            .py_0p5()
                            .rounded(px(999.))
                            .bg(p.bg_bubble_out)
                            .border_1()
                            .border_color(p.border_bubble_out)
                            .flex()
                            .items_center()
                            .gap_1p5()
                            .text_xs()
                            .text_color(p.fg_bubble_out)
                            .child(label)
                            .child(
                                div()
                                    .cursor_pointer()
                                    .text_color(p.fg_muted)
                                    .hover(move |s| s.text_color(p.fg_primary))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            if idx < this.new_recipients.len() {
                                                this.new_recipients.remove(idx);
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child("×"),
                            )
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.))
                            .child(
                                Input::new(&self.new_recipient_input)
                                    .small()
                                    .h(self.sp(30.)),
                            ),
                    ),
            )
            // Existing conversation quick banner (if selected recipients match a thread)
            .when_some(existing_thread, |el, existing| {
                let tid = existing.id;
                el.child(
                    div()
                        .px_5()
                        .py_2()
                        .border_b_1()
                        .border_color(p.border_hairline)
                        .bg(p.bg_sidebar)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(
                            div()
                                .text_xs()
                                .text_color(p.fg_secondary)
                                .child(tr_fmt(
                                    "You already have a conversation with {}",
                                    &[&existing.display_name],
                                )),
                        )
                        .child(
                            Button::new("open-existing-thread")
                                .xsmall()
                                .outline()
                                .label(tr_text("Open conversation →"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.composing_new = false;
                                    this.select_thread(tid, Some(window), cx);
                                })),
                        ),
                )
            })
            // Contact suggestions directory
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("new-contacts-scroll")
                            .size_full()
                            .overflow_y_scroll()
                            .track_scroll(&self.new_contacts_scroll)
                            .px_5()
                            .py_3()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .px_2()
                                    .pb_1()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.fg_muted)
                                    .child(if q.is_empty() {
                                        tr_text("Contacts")
                                    } else {
                                        tr_text("Matching contacts")
                                    }),
                            )
                            .children(if matches.is_empty() {
                                vec![div()
                                    .px_2()
                                    .py_4()
                                    .text_xs()
                                    .text_color(p.fg_muted)
                                    .child(if q.is_empty() {
                                        tr_text("Type a phone number above and press Enter.")
                                    } else {
                                        tr_text("No matching contacts — press Enter to message this number directly.")
                                    })
                                    .into_any_element()]
                            } else {
                                matches
                                    .into_iter()
                                    .enumerate()
                                    .map(|(i, c)| {
                                        let phone = c.phone_normalized.clone();
                                        let name = c.name.clone();
                                        let disp = c.phone_display.clone();
                                        let already = self.new_recipients.contains(&phone);
                                        let is_cursor = i == active_contact_idx;
                                        div()
                                            .id(SharedString::from(format!("ct-{phone}")))
                                            .relative()
                                            .px_3()
                                            .py_2()
                                            .rounded(px(8.))
                                            .cursor_pointer()
                                            .bg(if is_cursor || already {
                                                p.bg_surface_selected
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .border_1()
                                            .border_color(if is_cursor {
                                                p.border_strong
                                            } else if already {
                                                p.border_hairline
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .hover(move |s| s.bg(p.bg_surface_hover))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.new_contact_idx = i;
                                                if let Some(pos) = this
                                                    .new_recipients
                                                    .iter()
                                                    .position(|x| x == &phone)
                                                {
                                                    this.new_recipients.remove(pos);
                                                } else {
                                                    this.new_recipients.push(phone.clone());
                                                    this.new_recipient_input.update(cx, |st, cx| {
                                                        st.set_value("", window, cx);
                                                    });
                                                    // Focus the message box immediately so you can type right away
                                                    // (clicking another contact still adds them for Group MMS!)
                                                    this.new_msg_input.update(cx, |st, cx| {
                                                        st.focus(window, cx);
                                                    });
                                                }
                                                cx.notify();
                                            }))
                                            .when(is_cursor, |row| {
                                                row.child(
                                                    div()
                                                        .absolute()
                                                        .left(px(3.))
                                                        .top(px(8.))
                                                        .bottom(px(8.))
                                                        .w(px(3.))
                                                        .rounded_full()
                                                        .bg(p.accent_blue),
                                                )
                                            })
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(p.fg_primary)
                                                            .child(name),
                                                    )
                                                    .child(
                                                        div()
                                                            .font_family(MONO_FONT_FAMILY)
                                                            .text_xs()
                                                            .text_color(p.fg_muted)
                                                            .child(disp),
                                                    ),
                                            )
                                            .when(already, |row| {
                                                row.child(
                                                    div()
                                                        .px_2()
                                                        .py_0p5()
                                                        .rounded(px(999.))
                                                        .bg(p.bg_bubble_out)
                                                        .text_xs()
                                                        .text_color(p.accent_blue)
                                                        .child(tr_text("Added")),
                                                )
                                            })
                                            .into_any_element()
                                    })
                                    .collect()
                            }),
                    )
                    .vertical_scrollbar(&self.new_contacts_scroll),
            )
            // Real inline message composer at bottom — clearly reflects active recipient(s)
            .child(
                div()
                    .px_4()
                    .py_2p5()
                    .border_t_1()
                    .border_color(p.border_hairline)
                    .bg(p.bg_sidebar)
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .when_some(recipient_summary, |el, summary| {
                        el.child(
                            div()
                                .px_1()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(p.fg_muted)
                                        .truncate()
                                        .child(tr_fmt("Sending to {}", &[&summary])),
                                )
                                .child(
                                    div()
                                        .id("add-more-rcpt")
                                        .track_focus(&self.focus_for("add-more-rcpt", cx))
                                        .cursor_pointer()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded(px(5.))
                                        .border_1()
                                        .border_color(gpui_kit::transparent_black())
                                        .text_xs()
                                        .text_color(p.accent_blue)
                                        .hover(|s| s.opacity(0.8))
                                        .focus_visible(focus_ring(p))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.new_recipient_input
                                                .update(cx, |st, cx| st.focus(window, cx));
                                            cx.notify();
                                        }))
                                        .on_key_down(cx.listener(
                                            |this, ev: &KeyDownEvent, window, cx| {
                                                if is_activate_key(ev) {
                                                    this.new_recipient_input
                                                        .update(cx, |st, cx| st.focus(window, cx));
                                                    cx.notify();
                                                    cx.stop_propagation();
                                                }
                                            },
                                        ))
                                        .child(tr_text("+ Add recipient")),
                                ),
                        )
                    })
                    .child(
                        div()
                            .rounded(px(12.))
                            .bg(p.bg_composer)
                            .border_1()
                            .border_color(if has_recipients {
                                p.border_strong
                            } else {
                                p.border_hairline
                            })
                            .px_1p5()
                            .py_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div().flex_1().min_w_0().cursor_text().child(
                                    Textarea::new(&self.new_msg_input)
                                        .appearance(false)
                                        .small(),
                                ),
                            )
                            .child(
                                div()
                                    .id("send-new-msg-btn")
                                    .track_focus(&self.focus_for("send-new-msg-btn", cx))
                                    .cursor_pointer()
                                    .size(self.sp(30.))
                                    .flex_shrink_0()
                                    .rounded(px(8.))
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(if can_send {
                                        p.accent_blue
                                    } else {
                                        p.bg_surface
                                    })
                                    .focus_visible(move |s| {
                                        if can_send {
                                            s.border_color(p.fg_primary)
                                        } else {
                                            s.border_color(p.accent_blue).bg(p.bg_surface_hover)
                                        }
                                    })
                                    .tooltip(tip(tr_text("Send message (Enter)")))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_new_message(window, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, ev: &KeyDownEvent, window, cx| {
                                            if is_activate_key(ev) {
                                                this.send_new_message(window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(icons::send(
                                        14. * self.ui_scale,
                                        if can_send {
                                            rgb(0xFFFFFF).into()
                                        } else {
                                            p.fg_muted
                                        },
                                    )),
                            ),
                    ),
            )
    }

    /// Unified modal dialog shell (consistent backdrop, z-index, sizing, header with optional Back button,
    /// × close, scroll isolation, and keyboard focus trap).
    fn render_modal_shell(
        &self,
        backdrop_id: &'static str,
        title: &'static str,
        width: Pixels,
        body: impl IntoElement,
        p: PostPalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let can_back = self.can_go_back_modal();
        deferred(
            div()
                .id(backdrop_id)
                .absolute()
                .inset_0()
                .occlude()
                .on_scroll(|_, _, cx| cx.stop_propagation())
                .bg(p.overlay)
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                    if ev.standard_click() {
                        this.close_all_modals(Some(window), cx);
                    }
                }))
                .child(
                    div()
                        .id("modal-card")
                        .track_focus(&self.modal_focus_handle)
                        .w(width)
                        .max_w(relative(0.92))
                        .max_h(relative(0.88))
                        .rounded(px(14.))
                        .bg(p.bg_surface)
                        .border_1()
                        .border_color(p.border_strong)
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex_shrink_0()
                                .px_5()
                                .py_3p5()
                                .border_b_1()
                                .border_color(p.border_hairline)
                                .flex()
                                .justify_between()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .when(can_back, |el| {
                                            el.child(
                                                div()
                                                    .id("modal-back")
                                                    .track_focus(
                                                        &self.focus_for("modal-back", cx),
                                                    )
                                                    .cursor_pointer()
                                                    .size(px(26.))
                                                    .rounded(px(6.))
                                                    .border_1()
                                                    .border_color(gpui_kit::transparent_black())
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                                    .focus_visible(focus_ring(p))
                                                    .tooltip(tip(tr_text("Back (Esc)")))
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.pop_modal(window, cx);
                                                    }))
                                                    .on_key_down(cx.listener(
                                                        |this, ev: &KeyDownEvent, window, cx| {
                                                            if is_activate_key(ev) {
                                                                this.pop_modal(window, cx);
                                                                cx.stop_propagation();
                                                            }
                                                        },
                                                    ))
                                                    .child(icons::arrow_left(14., p.fg_secondary)),
                                            )
                                        })
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(p.fg_primary)
                                                .child(title),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("modal-close")
                                        .track_focus(&self.focus_for("modal-close", cx))
                                        .cursor_pointer()
                                        .size(px(26.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(gpui_kit::transparent_black())
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(move |s| s.bg(p.bg_surface_hover))
                                        .focus_visible(focus_ring(p))
                                        .tooltip(tip(if can_back {
                                            tr_text("Close")
                                        } else {
                                            tr_text("Close (Esc)")
                                        }))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_all_modals(Some(window), cx);
                                        }))
                                        .on_key_down(cx.listener(
                                            |this, ev: &KeyDownEvent, window, cx| {
                                                if is_activate_key(ev) {
                                                    this.close_all_modals(Some(window), cx);
                                                    cx.stop_propagation();
                                                }
                                            },
                                        ))
                                        .child(icons::x(14., p.fg_muted)),
                                ),
                        )
                        .child(body),
                ),
        )
        .with_priority(LAYER_MODAL)
        .into_any_element()
    }

    fn render_modal_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.palette();

        if let Some(ref img_path) = self.lightbox_path {
            let copy_path = img_path.clone();
            let menu_pos = self.lightbox_menu_pos;
            return Some(
                deferred(
                    div()
                        .id("lightbox")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .bg(rgba(0x000000E0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_8()
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, ev: &ClickEvent, _, cx| {
                            if !ev.standard_click() {
                                return;
                            }
                            if this.lightbox_menu_pos.is_some() {
                                this.lightbox_menu_pos = None;
                            } else {
                                this.lightbox_path = None;
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .id("lightbox-img")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        if this.lightbox_menu_pos.is_some() {
                                            this.lightbox_menu_pos = None;
                                            cx.notify();
                                        }
                                        cx.stop_propagation();
                                    }),
                                )
                                .on_click(|_, _, cx| cx.stop_propagation())
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                                        this.lightbox_menu_pos = Some(ev.position);
                                        cx.stop_propagation();
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    img(img_path.clone())
                                        .max_w(px(960.))
                                        .max_h(px(760.))
                                        .object_fit(ObjectFit::Contain),
                                ),
                        )
                        .when_some(menu_pos, |el, pos| {
                            el.child(
                                div()
                                    .id("lightbox-ctx-menu")
                                    .absolute()
                                    .left(pos.x)
                                    .top(pos.y)
                                    .w(px(156.))
                                    .p_1p5()
                                    .rounded(px(10.))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_strong)
                                    .flex()
                                    .flex_col()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(|_, _, cx| cx.stop_propagation())
                                    .child(
                                        div()
                                            .id("lightbox-ctx-copy")
                                            .cursor_pointer()
                                            .px_2p5()
                                            .py_1p5()
                                            .rounded(px(6.))
                                            .hover(move |s| s.bg(p.bg_surface_hover))
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.lightbox_menu_pos = None;
                                                this.copy_image(
                                                    copy_path.clone(),
                                                    "lightbox-img",
                                                    cx,
                                                );
                                            }))
                                            .child(icons::copy(13., p.fg_secondary))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(p.fg_primary)
                                                    .child(tr_text("Copy image")),
                                            ),
                                    ),
                            )
                        })
                        .when(self.is_copied("lightbox-img"), |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(20.))
                                    .right(px(20.))
                                    .size(px(32.))
                                    .rounded_full()
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_strong)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icons::check(16., p.accent_green)),
                            )
                        }),
                )
                .with_priority(LAYER_LIGHTBOX)
                .into_any_element(),
            );
        }

        match self.active_modal() {
            None => None,
            Some(ModalKind::QuickSwitcher) => {
                let qj_query = self.quick_jump_input.read(cx).value().trim().to_string();
                let items = self.build_quick_jump_items(cx);
                let active_idx = self.quick_jump_idx.min(items.len().saturating_sub(1));
                Some(
                    deferred(
                        div()
                            .id("qj-backdrop")
                            .absolute()
                            .inset_0()
                            .occlude()
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .bg(p.overlay)
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, ev: &ClickEvent, window, cx| {
                                if ev.standard_click() {
                                    this.close_all_modals(Some(window), cx);
                                }
                            }))
                            .child(
                                div()
                                    .id("qj-card")
                                    .w(self.sp(540.))
                                    .max_w(relative(0.92))
                                    .h(self.sp(460.))
                                    .max_h(relative(0.84))
                                    .rounded(px(12.))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_strong)
                                    .flex()
                                    .flex_col()
                                    .overflow_hidden()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .on_click(|_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .p_3()
                                        .border_b_1()
                                        .border_color(p.border_hairline)
                                        .bg(p.bg_surface)
                                        .child(
                                            Input::new(&self.quick_jump_input)
                                                .small()
                                                .h(self.sp(34.)),
                                        ),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .flex_1()
                                        .min_h_0()
                                        .overflow_hidden()
                                        .bg(p.bg_surface)
                                        .child(
                                            div()
                                                .id("qj-scroll")
                                                .size_full()
                                                .overflow_y_scroll()
                                                .track_scroll(&self.quick_jump_scroll)
                                                .p_2()
                                                .pr_3()
                                                .flex()
                                                .flex_col()
                                                .gap_0p5()
                                                .children(if items.is_empty() {
                                                    vec![div()
                                                        .p_6()
                                                        .text_center()
                                                        .text_xs()
                                                        .text_color(p.fg_muted)
                                                        .child(tr_text("No matches"))
                                                        .into_any_element()]
                                                } else {
                                                    let mut nodes: Vec<AnyElement> = Vec::new();
                                                    let mut last_cat = "";
                                                    for (i, item) in items.into_iter().enumerate() {
                                                        if item.category != last_cat {
                                                            last_cat = item.category;
                                                            nodes.push(
                                                                div()
                                                                    .px_3()
                                                                    .pt(if i == 0 {
                                                                        px(4.)
                                                                    } else {
                                                                        px(10.)
                                                                    })
                                                                    .pb_1()
                                                                    .text_size(rems(10.5 / 16.))
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                                    .text_color(p.fg_muted)
                                                                    .child(item.category)
                                                                    .into_any_element(),
                                                            );
                                                        }
                                                        let selected = i == active_idx;
                                                        let action = item.action.clone();
                                                        let match_style = HighlightStyle {
                                                            color: Some(p.accent_amber),
                                                            ..Default::default()
                                                        };
                                                        let title_el = highlighted_inline_text(
                                                            item.title,
                                                            &qj_query,
                                                            match_style,
                                                        );
                                                        let sub_text = excerpt_around_match(
                                                            &item.subtitle,
                                                            &qj_query,
                                                        );
                                                        let sub_el = highlighted_inline_text(
                                                            sub_text,
                                                            &qj_query,
                                                            match_style,
                                                        );
                                                        nodes.push(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "qj-it-{i}"
                                                                )))
                                                                .px_3()
                                                                .py_2()
                                                                .rounded(px(8.))
                                                                .cursor_pointer()
                                                                .bg(if selected {
                                                                    p.bg_surface_selected
                                                                } else {
                                                                    gpui_kit::transparent_black()
                                                                })
                                                                .hover(move |s| {
                                                                    s.bg(p.bg_surface_hover)
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        this.activate_quick_jump_item(
                                                                            action.clone(),
                                                                            window,
                                                                            cx,
                                                                        );
                                                                    },
                                                                ))
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .gap_3()
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .min_w_0()
                                                                        .flex()
                                                                        .flex_col()
                                                                        .child(
                                                                            div()
                                                                                .text_sm()
                                                                                .font_weight(
                                                                                    FontWeight::SEMIBOLD,
                                                                                )
                                                                                .text_color(
                                                                                    p.fg_primary,
                                                                                )
                                                                                .truncate()
                                                                                .child(title_el),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .text_xs()
                                                                                .text_color(
                                                                                    p.fg_muted,
                                                                                )
                                                                                .truncate()
                                                                                .child(sub_el),
                                                                        ),
                                                                )
                                                                .when_some(item.meta, |row, meta| {
                                                                    row.child(
                                                                        div()
                                                                            .px_1p5()
                                                                            .py_0p5()
                                                                            .rounded(px(4.))
                                                                            .bg(p.bg_canvas)
                                                                            .font_family(
                                                                                MONO_FONT_FAMILY,
                                                                            )
                                                                            .text_size(rems(10. / 16.))
                                                                            .text_color(p.fg_muted)
                                                                            .child(meta),
                                                                    )
                                                                })
                                                                .into_any_element(),
                                                        );
                                                    }
                                                    nodes
                                                }),
                                        )
                                        .vertical_scrollbar(&self.quick_jump_scroll),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .px_3()
                                        .py_2()
                                        .bg(p.bg_sidebar)
                                        .border_t_1()
                                        .border_color(p.border_hairline)
                                        .font_family(MONO_FONT_FAMILY)
                                        .text_size(rems(10.5 / 16.))
                                        .text_color(p.fg_muted)
                                        .child(tr_text("↑/↓ select · Enter open · Esc close")),
                                ),
                            ),
                    )
                    .with_priority(LAYER_MODAL)
                    .into_any_element(),
                )
            }
            Some(ModalKind::Shortcuts) => {
                let zoom_keys = format!("{K_ZOOM_IN} / {K_ZOOM_OUT} / {K_ZOOM_RESET}");
                let find_step_keys = format!("{K_FIND_NEXT} / {K_FIND_PREV}");
                let rows: [(String, &str); 14] = [
                    (
                        K_SEARCH_PAIR.into(),
                        tr_text("Global search & jump (chats, messages, commands)"),
                    ),
                    (K_FIND.into(), tr_text("Find inside current conversation")),
                    (find_step_keys, tr_text("Next / previous match in conversation")),
                    (K_NEW_MSG.into(), tr_text("New message / Group MMS")),
                    (format!("{K_RESYNC} / F5"), tr_text("Resync messages with phone")),
                    (zoom_keys, tr_text("Zoom in / out / reset (80%–150%)")),
                    (
                        "Tab / Shift+Tab".into(),
                        tr_text("Navigate controls (↑/↓/Home/End in chat list)"),
                    ),
                    (K_CYCLE_CHAT.into(), tr_text("Previous / next conversation")),
                    (K_THEME.into(), tr_text("Cycle System / Light / Dark mode")),
                    (
                        K_PASTE.into(),
                        tr_text("Paste clipboard image or file into composer"),
                    ),
                    (K_ATTACH.into(), tr_text("Attach photo or media file")),
                    ("Enter / Shift+Enter".into(), tr_text("Send message / insert newline")),
                    ("PageUp / PageDown".into(), tr_text("Scroll conversation history")),
                    (
                        "Esc".into(),
                        tr_text("Go back or close bar, compose view, dialog, or lightbox"),
                    ),
                ];
                let body = div()
                    .id("sc-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_5()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .children(rows.into_iter().map(|(keys, desc)| {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .py_1()
                            .border_b_1()
                            .border_color(p.border_hairline)
                            .child(div().text_xs().text_color(p.fg_secondary).child(desc))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_2()
                                    .py_0p5()
                                    .rounded(px(4.))
                                    .bg(p.bg_canvas)
                                    .border_1()
                                    .border_color(p.border_hairline)
                                    .font_family(MONO_FONT_FAMILY)
                                    .text_size(rems(11. / 16.))
                                    .text_color(p.fg_primary)
                                    .child(keys),
                            )
                    }));
                Some(self.render_modal_shell(
                    "shortcuts-backdrop",
                    tr_text("Keyboard Shortcuts"),
                    self.sp(460.),
                    body,
                    p,
                    cx,
                ))
            }
            Some(ModalKind::PairSettings) => {
                let paired = self.engine.is_paired()
                    || matches!(self.connection, ConnectionState::Connected { .. });
                let phone = self
                    .engine
                    .paired_phone_name()
                    .unwrap_or_else(|| "Mudita Kompakt".into());
                let my_id = self.engine.endpoint_id();
                let short_id = if my_id.len() > 14 {
                    format!("{}…{}", &my_id[..6], &my_id[my_id.len() - 6..])
                } else {
                    my_id.clone()
                };
                let id_for_copy = my_id.clone();
                let is_direct_only = self.direct_only;
                let confirm_unpair = self.confirm_unpair;
                let batt = self
                    .phone_status
                    .as_ref()
                    .and_then(|s| s.battery_pct)
                    .map(|b| format!(" · {b}%"))
                    .unwrap_or_default();
                let (conn_dot, conn_text) = match &self.connection {
                    ConnectionState::Connected { direct, rtt_ms, .. } => {
                        let rtt = rtt_ms.map(|ms| format!(" · {ms} ms")).unwrap_or_default();
                        if *direct {
                            (
                                p.accent_green,
                                tr_fmt("Direct P2P{}{}", &[&rtt, &batt]),
                            )
                        } else {
                            (
                                p.accent_amber,
                                tr_fmt("Relayed (E2E){}{}", &[&rtt, &batt]),
                            )
                        }
                    }
                    ConnectionState::Connecting => (p.accent_amber, tr_text("Connecting…").into()),
                    ConnectionState::Offline { .. } => (
                        p.accent_red,
                        if is_direct_only {
                            tr_text("Offline · Local only").into()
                        } else {
                            tr_text("Offline").into()
                        },
                    ),
                    ConnectionState::Unpaired => (p.fg_muted, tr_text("Not paired").into()),
                };

                let general_section = div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .child(
                        div()
                            .px_1()
                            .font_family(MONO_FONT_FAMILY)
                            .text_size(rems(10.5 / 16.))
                            .text_color(p.fg_muted)
                            .child(tr_text("GENERAL")),
                    )
                    .child(
                        div()
                            .rounded(px(10.))
                            .bg(p.bg_canvas)
                            .border_1()
                            .border_color(p.border_hairline)
                            .overflow_hidden()
                            .flex()
                            .flex_col()
                            // Appearance row
                            .child(
                                div()
                                    .px_3p5()
                                    .py_2p5()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.fg_primary)
                                            .child(tr_text("Appearance")),
                                    )
                                    .child(
                                        div()
                                            .p_0p5()
                                            .rounded(px(7.))
                                            .bg(p.bg_surface)
                                            .border_1()
                                            .border_color(p.border_hairline)
                                            .flex()
                                            .items_center()
                                            .gap_0p5()
                                            .children(
                                                [
                                                    ("pref-system", ThemePreference::System),
                                                    ("pref-dark", ThemePreference::Dark),
                                                    ("pref-light", ThemePreference::Light),
                                                ]
                                                .into_iter()
                                                .map(|(id, pref)| {
                                                    let active = self.theme_pref == pref;
                                                    let fh = self.focus_for(id, cx);
                                                    div()
                                                        .id(id)
                                                        .track_focus(&fh)
                                                        .cursor_pointer()
                                                        .px_2p5()
                                                        .py_0p5()
                                                        .rounded(px(5.))
                                                        .border_1()
                                                        .border_color(gpui_kit::transparent_black())
                                                        .bg(if active {
                                                            p.bg_surface_selected
                                                        } else {
                                                            gpui_kit::transparent_black()
                                                        })
                                                        .focus_visible(focus_ring(p))
                                                        .text_xs()
                                                        .text_color(if active {
                                                            p.fg_primary
                                                        } else {
                                                            p.fg_muted
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, window, cx| {
                                                                this.set_theme_preference(
                                                                    pref, window, cx,
                                                                );
                                                            },
                                                        ))
                                                        .on_key_down(cx.listener(
                                                            move |this,
                                                                  ev: &KeyDownEvent,
                                                                  window,
                                                                  cx| {
                                                                if is_activate_key(ev) {
                                                                    this.set_theme_preference(
                                                                        pref, window, cx,
                                                                    );
                                                                    cx.stop_propagation();
                                                                }
                                                            },
                                                        ))
                                                        .child(pref.label())
                                                }),
                                            ),
                                    ),
                            )
                            .child(div().w_full().h(px(1.)).bg(p.border_hairline))
                            // Text size / Zoom row (80%–150%)
                            .child({
                                let zoom_pct = (self.ui_scale * 100.0).round() as i32;
                                let at_min = self.ui_scale <= theme::MIN_UI_SCALE + 0.001;
                                let at_max = self.ui_scale >= theme::MAX_UI_SCALE - 0.001;
                                div()
                                    .px_3p5()
                                    .py_2p5()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.fg_primary)
                                            .child(tr_text("Text size")),
                                    )
                                    .child(
                                        div()
                                            .p_0p5()
                                            .rounded(px(7.))
                                            .bg(p.bg_surface)
                                            .border_1()
                                            .border_color(p.border_hairline)
                                            .flex()
                                            .items_center()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .id("pref-zoom-out")
                                                    .track_focus(
                                                        &self.focus_for("pref-zoom-out", cx),
                                                    )
                                                    .when(!at_min, |el| el.cursor_pointer())
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded(px(5.))
                                                    .border_1()
                                                    .border_color(gpui_kit::transparent_black())
                                                    .hover(move |s| {
                                                        if at_min {
                                                            s
                                                        } else {
                                                            s.bg(p.bg_surface_hover)
                                                        }
                                                    })
                                                    .focus_visible(focus_ring(p))
                                                    .tooltip(tip_string(tr_fmt(
                                                        "Zoom out ({})",
                                                        &[&K_ZOOM_OUT],
                                                    )))
                                                    .text_xs()
                                                    .font_family(MONO_FONT_FAMILY)
                                                    .text_color(if at_min {
                                                        p.fg_muted
                                                    } else {
                                                        p.fg_primary
                                                    })
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.adjust_ui_scale(
                                                            -0.1, false, window, cx,
                                                        );
                                                    }))
                                                    .on_key_down(cx.listener(
                                                        |this, ev: &KeyDownEvent, window, cx| {
                                                            if is_activate_key(ev) {
                                                                this.adjust_ui_scale(
                                                                    -0.1, false, window, cx,
                                                                );
                                                                cx.stop_propagation();
                                                            }
                                                        },
                                                    ))
                                                    .child("−"),
                                            )
                                            .child(
                                                div()
                                                    .id("pref-zoom-reset")
                                                    .track_focus(
                                                        &self.focus_for("pref-zoom-reset", cx),
                                                    )
                                                    .cursor_pointer()
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded(px(5.))
                                                    .border_1()
                                                    .border_color(gpui_kit::transparent_black())
                                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                                    .focus_visible(focus_ring(p))
                                                    .tooltip(tip_string(tr_fmt(
                                                        "Reset to 100% ({})",
                                                        &[&K_ZOOM_RESET],
                                                    )))
                                                    .font_family(MONO_FONT_FAMILY)
                                                    .text_xs()
                                                    .text_color(p.fg_primary)
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.set_ui_scale(1.0, false, window, cx);
                                                    }))
                                                    .on_key_down(cx.listener(
                                                        |this, ev: &KeyDownEvent, window, cx| {
                                                            if is_activate_key(ev) {
                                                                this.set_ui_scale(
                                                                    1.0, false, window, cx,
                                                                );
                                                                cx.stop_propagation();
                                                            }
                                                        },
                                                    ))
                                                    .child(format!("{zoom_pct}%")),
                                            )
                                            .child(
                                                div()
                                                    .id("pref-zoom-in")
                                                    .track_focus(
                                                        &self.focus_for("pref-zoom-in", cx),
                                                    )
                                                    .when(!at_max, |el| el.cursor_pointer())
                                                    .px_2()
                                                    .py_0p5()
                                                    .rounded(px(5.))
                                                    .border_1()
                                                    .border_color(gpui_kit::transparent_black())
                                                    .hover(move |s| {
                                                        if at_max {
                                                            s
                                                        } else {
                                                            s.bg(p.bg_surface_hover)
                                                        }
                                                    })
                                                    .focus_visible(focus_ring(p))
                                                    .tooltip(tip_string(tr_fmt(
                                                        "Zoom in ({})",
                                                        &[&K_ZOOM_IN],
                                                    )))
                                                    .text_xs()
                                                    .font_family(MONO_FONT_FAMILY)
                                                    .text_color(if at_max {
                                                        p.fg_muted
                                                    } else {
                                                        p.fg_primary
                                                    })
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.adjust_ui_scale(
                                                            0.1, false, window, cx,
                                                        );
                                                    }))
                                                    .on_key_down(cx.listener(
                                                        |this, ev: &KeyDownEvent, window, cx| {
                                                            if is_activate_key(ev) {
                                                                this.adjust_ui_scale(
                                                                    0.1, false, window, cx,
                                                                );
                                                                cx.stop_propagation();
                                                            }
                                                        },
                                                    ))
                                                    .child("+"),
                                            ),
                                    )
                            })
                            .child(div().w_full().h(px(1.)).bg(p.border_hairline))
                            // Notifications toggle row
                            .child({
                                let notifs_on = self.notifications_enabled;
                                div()
                                    .id("toggle-notifications")
                                    .track_focus(&self.focus_for("toggle-notifications", cx))
                                    .cursor_pointer()
                                    .px_3p5()
                                    .py_2p5()
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black())
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .focus_visible(focus_ring(p))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_notifications(cx);
                                    }))
                                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                        if is_activate_key(ev) {
                                            this.toggle_notifications(cx);
                                            cx.stop_propagation();
                                        }
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.fg_primary)
                                                    .child(tr_text("Notifications")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(rems(11. / 16.))
                                                    .text_color(p.fg_muted)
                                                    .child(tr_text("Desktop alerts for incoming messages")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(34.))
                                            .h(px(18.))
                                            .rounded(px(999.))
                                            .p(px(2.))
                                            .bg(if notifs_on {
                                                p.accent_green
                                            } else {
                                                p.border_strong
                                            })
                                            .flex()
                                            .items_center()
                                            .when(notifs_on, |el| el.justify_end())
                                            .when(!notifs_on, |el| el.justify_start())
                                            .child(
                                                div()
                                                    .size(px(14.))
                                                    .rounded_full()
                                                    .bg(rgb(0xFFFFFF)),
                                            ),
                                    )
                            })
                            .child(div().w_full().h(px(1.)).bg(p.border_hairline))
                            // Updates status & action row
                            .child({
                                let up_status = self.effective_update_status(cx);
                                let summary =
                                    updater::status_summary(&up_status, env!("CARGO_PKG_VERSION"));
                                let is_err = matches!(up_status, UpdateStatus::Errored(_));
                                let is_ready = matches!(
                                    up_status,
                                    UpdateStatus::Available(_) | UpdateStatus::Staged(_)
                                );
                                let is_busy = matches!(
                                    up_status,
                                    UpdateStatus::Checking | UpdateStatus::Installing
                                );
                                let (btn_label, btn_primary) =
                                    if updater::requires_manual_download(&up_status) {
                                        (tr_text("Download ↗"), false)
                                    } else {
                                        match &up_status {
                                            UpdateStatus::Checking => {
                                                (tr_text("Checking…"), false)
                                            }
                                            UpdateStatus::Installing => {
                                                (tr_text("Installing…"), false)
                                            }
                                            UpdateStatus::Available(_) => {
                                                if updater::can_self_update() {
                                                    (tr_text("Update"), true)
                                                } else {
                                                    (tr_text("Download ↗"), false)
                                                }
                                            }
                                            UpdateStatus::Downloading { .. } => {
                                                (tr_text("Cancel"), false)
                                            }
                                            UpdateStatus::Staged(_) => (tr_text("Restart"), true),
                                            UpdateStatus::Errored(_) => (tr_text("Retry"), false),
                                            _ => (tr_text("Check"), false),
                                        }
                                    };
                                div()
                                    .px_3p5()
                                    .py_2p5()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.fg_primary)
                                                    .child(tr_text("Updates")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(rems(11. / 16.))
                                                    .text_color(if is_err {
                                                        p.accent_red
                                                    } else if is_ready {
                                                        p.accent_green
                                                    } else {
                                                        p.fg_muted
                                                    })
                                                    .truncate()
                                                    .child(summary),
                                            ),
                                    )
                                    .child(self.render_update_action_button(
                                        "btn-update-action",
                                        btn_label,
                                        btn_primary,
                                        is_busy,
                                        cx,
                                    ))
                            })
                            .child(div().w_full().h(px(1.)).bg(p.border_hairline))
                            // Auto update check toggle row
                            .child({
                                let auto_on = self.auto_update_check;
                                div()
                                    .id("toggle-auto-updates")
                                    .track_focus(&self.focus_for("toggle-auto-updates", cx))
                                    .cursor_pointer()
                                    .px_3p5()
                                    .py_2p5()
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black())
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .focus_visible(focus_ring(p))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_3()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_auto_update_check(cx);
                                    }))
                                    .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                                        if is_activate_key(ev) {
                                            this.toggle_auto_update_check(cx);
                                            cx.stop_propagation();
                                        }
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .flex()
                                            .flex_col()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.fg_primary)
                                                    .child(tr_text("Check for updates")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(rems(11. / 16.))
                                                    .text_color(p.fg_muted)
                                                    .child(tr_text(
                                                        "Daily GitHub check · no identifiers sent",
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w(px(34.))
                                            .h(px(18.))
                                            .rounded(px(999.))
                                            .p(px(2.))
                                            .bg(if auto_on {
                                                p.accent_green
                                            } else {
                                                p.border_strong
                                            })
                                            .flex()
                                            .items_center()
                                            .when(auto_on, |el| el.justify_end())
                                            .when(!auto_on, |el| el.justify_start())
                                            .child(
                                                div()
                                                    .size(px(14.))
                                                    .rounded_full()
                                                    .bg(rgb(0xFFFFFF)),
                                            ),
                                    )
                            })
                            .child(div().w_full().h(px(1.)).bg(p.border_hairline))
                            // Keyboard shortcuts row
                            .child(
                                div()
                                    .id("open-sc-from-settings")
                                    .track_focus(&self.focus_for("open-sc-from-settings", cx))
                                    .cursor_pointer()
                                    .px_3p5()
                                    .py_2p5()
                                    .border_1()
                                    .border_color(gpui_kit::transparent_black())
                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                    .focus_visible(focus_ring(p))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.push_modal(ModalKind::Shortcuts, window, cx);
                                    }))
                                    .on_key_down(cx.listener(
                                        |this, ev: &KeyDownEvent, window, cx| {
                                            if is_activate_key(ev) {
                                                this.push_modal(ModalKind::Shortcuts, window, cx);
                                                cx.stop_propagation();
                                            }
                                        },
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(icons::keyboard(14., p.fg_secondary))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.fg_primary)
                                                    .child(tr_text("Keyboard shortcuts")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .child(
                                                div()
                                                    .font_family(MONO_FONT_FAMILY)
                                                    .text_size(rems(10.5 / 16.))
                                                    .text_color(p.fg_muted)
                                                    .child(K_SHORTCUTS),
                                            )
                                            .child(icons::chevron_right(13., p.fg_muted)),
                                    ),
                            ),
                    );

                let body = div()
                    .id("settings-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_5()
                    .flex()
                    .flex_col()
                    .gap_4()
                    // Section 1: General preferences
                    .child(general_section)
                    // Section 2: Phone & Sync
                    .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap_1p5()
                                                .child(
                                                    div()
                                                        .px_1()
                                                        .font_family(MONO_FONT_FAMILY)
                                                        .text_size(rems(10.5 / 16.))
                                                        .text_color(p.fg_muted)
                                                        .child(tr_text("SYNC")),
                                                )
                                                .child(
                                                    div()
                                                        .rounded(px(10.))
                                                        .bg(p.bg_canvas)
                                                        .border_1()
                                                        .border_color(p.border_hairline)
                                                        .overflow_hidden()
                                                        .flex()
                                                        .flex_col()
                                                        .when(paired, |card| {
                                                            card.child(
                                                                div()
                                                                    .px_3p5()
                                                                    .py_3()
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_between()
                                                                    .gap_3()
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_3()
                                                                            .child(
                                                                                div()
                                                                                    .size(px(34.))
                                                                                    .rounded(px(8.))
                                                                                    .bg(p.bg_surface)
                                                                                    .border_1()
                                                                                    .border_color(
                                                                                        p.border_hairline,
                                                                                    )
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .justify_center()
                                                                                    .child(
                                                                                        icons::smartphone(
                                                                                            16.,
                                                                                            p.fg_primary,
                                                                                        ),
                                                                                    ),
                                                                            )
                                                                            .child(
                                                                                div()
                                                                                    .flex()
                                                                                    .flex_col()
                                                                                    .gap_0p5()
                                                                                    .child(
                                                                                        div()
                                                                                            .text_sm()
                                                                                            .font_weight(
                                                                                                FontWeight::MEDIUM,
                                                                                            )
                                                                                            .text_color(
                                                                                                p.fg_primary,
                                                                                            )
                                                                                            .child(
                                                                                                phone,
                                                                                            ),
                                                                                    )
                                                                                    .child(
                                                                                        div()
                                                                                            .flex()
                                                                                            .items_center()
                                                                                            .gap_1p5()
                                                                                            .child(
                                                                                                div()
                                                                                                    .size(px(
                                                                                                        6.,
                                                                                                    ))
                                                                                                    .rounded_full()
                                                                                                    .bg(conn_dot),
                                                                                            )
                                                                                            .child(
                                                                                                div()
                                                                                                    .text_xs()
                                                                                                    .text_color(
                                                                                                        p.fg_muted,
                                                                                                    )
                                                                                                    .child(
                                                                                                        conn_text,
                                                                                                    ),
                                                                                            ),
                                                                                    ),
                                                                            ),
                                                                    )
                                                                    .child(
                                                                        div()
                                                                            .flex()
                                                                            .items_center()
                                                                            .gap_1()
                                                                            .child(
                                                                                div()
                                                                                    .id("btn-resync")
                                                                                    .track_focus(
                                                                                        &self.focus_for(
                                                                                            "btn-resync",
                                                                                            cx,
                                                                                        ),
                                                                                    )
                                                                                    .cursor_pointer()
                                                                                    .size(px(28.))
                                                                                    .rounded(px(6.))
                                                                                    .border_1()
                                                                                    .border_color(
                                                                                        gpui_kit::transparent_black(),
                                                                                    )
                                                                                    .flex()
                                                                                    .items_center()
                                                                                    .justify_center()
                                                                                    .hover(move |s| {
                                                                                        s.bg(
                                                                                            p.bg_surface_hover,
                                                                                        )
                                                                                    })
                                                                                    .focus_visible(
                                                                                        focus_ring(p),
                                                                                    )
                                                                                    .tooltip(tip_string(tr_fmt(
                                                                                        "Resync messages from phone ({})",
                                                                                        &[&K_RESYNC],
                                                                                    )))
                                                                                    .on_click(
                                                                                        cx.listener(
                                                                                            |this,
                                                                                             _,
                                                                                             _,
                                                                                             cx| {
                                                                                                this.trigger_resync(cx);
                                                                                            },
                                                                                        ),
                                                                                    )
                                                                                    .on_key_down(
                                                                                        cx.listener(
                                                                                            |this,
                                                                                             ev: &KeyDownEvent,
                                                                                             _,
                                                                                             cx| {
                                                                                                if is_activate_key(ev) {
                                                                                                    this.trigger_resync(cx);
                                                                                                    cx.stop_propagation();
                                                                                                }
                                                                                            },
                                                                                        ),
                                                                                    )
                                                                                    .child(
                                                                                        icons::refresh(
                                                                                            14.,
                                                                                            p.fg_secondary,
                                                                                        ),
                                                                                    ),
                                                                            )
                                                                            .when(
                                                                                !confirm_unpair,
                                                                                |el| {
                                                                                    el.child(
                                                                                        div()
                                                                                            .id("btn-unpair")
                                                                                            .track_focus(
                                                                                                &self.focus_for(
                                                                                                    "btn-unpair",
                                                                                                    cx,
                                                                                                ),
                                                                                            )
                                                                                            .cursor_pointer()
                                                                                            .size(px(
                                                                                                28.,
                                                                                            ))
                                                                                            .rounded(
                                                                                                px(6.),
                                                                                            )
                                                                                            .border_1()
                                                                                            .border_color(
                                                                                                gpui_kit::transparent_black(),
                                                                                            )
                                                                                            .flex()
                                                                                            .items_center()
                                                                                            .justify_center()
                                                                                            .hover(
                                                                                                move |s| {
                                                                                                    s.bg(
                                                                                                        p.bg_surface_hover,
                                                                                                    )
                                                                                                },
                                                                                            )
                                                                                            .focus_visible(
                                                                                                focus_ring(p),
                                                                                            )
                                                                                            .tooltip(tip(tr_text(
                                                                                                "Unpair phone",
                                                                                            )))
                                                                                            .on_click(
                                                                                                cx.listener(
                                                                                                    |this,
                                                                                                     _,
                                                                                                     _,
                                                                                                     cx| {
                                                                                                        this.confirm_unpair = true;
                                                                                                        cx.notify();
                                                                                                    },
                                                                                                ),
                                                                                            )
                                                                                            .on_key_down(
                                                                                                cx.listener(
                                                                                                    |this,
                                                                                                     ev: &KeyDownEvent,
                                                                                                     _,
                                                                                                     cx| {
                                                                                                        if is_activate_key(ev) {
                                                                                                            this.confirm_unpair = true;
                                                                                                            cx.notify();
                                                                                                            cx.stop_propagation();
                                                                                                        }
                                                                                                    },
                                                                                                ),
                                                                                            )
                                                                                            .child(
                                                                                                icons::unlink(
                                                                                                    14.,
                                                                                                    p.fg_muted,
                                                                                                ),
                                                                                            ),
                                                                                    )
                                                                                },
                                                                            )
                                                                            .when(
                                                                                confirm_unpair,
                                                                                |el| {
                                                                                    el.child(
                                                                                        Button::new(
                                                                                            "btn-unpair-confirm",
                                                                                        )
                                                                                        .xsmall()
                                                                                        .danger()
                                                                                        .label(
                                                                                            tr_text("Unpair"),
                                                                                        )
                                                                                        .on_click(
                                                                                            cx.listener(
                                                                                                |this,
                                                                                                 _,
                                                                                                 _,
                                                                                                 cx| {
                                                                                                    this.confirm_unpair = false;
                                                                                                    let engine = this.engine.clone();
                                                                                                    this.rt.spawn(async move {
                                                                                                        let _ = engine.unpair().await;
                                                                                                    });
                                                                                                    this.close_all_modals(None, cx);
                                                                                                },
                                                                                            ),
                                                                                        ),
                                                                                    )
                                                                                },
                                                                            ),
                                                                    ),
                                                            )
                                                            .child(
                                                                div()
                                                                    .w_full()
                                                                    .h(px(1.))
                                                                    .bg(p.border_hairline),
                                                            )
                                                        })
                                                        // Local / Direct-only toggle row
                                                        .child(
                                                            div()
                                                                .id("toggle-direct-only")
                                                                .track_focus(&self.focus_for(
                                                                    "toggle-direct-only",
                                                                    cx,
                                                                ))
                                                                .cursor_pointer()
                                                                .px_3p5()
                                                                .py_3()
                                                                .border_1()
                                                                .border_color(
                                                                    gpui_kit::transparent_black(),
                                                                )
                                                                .hover(move |s| {
                                                                    s.bg(p.bg_surface_hover)
                                                                })
                                                                .focus_visible(focus_ring(p))
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .gap_3()
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.toggle_direct_only(cx);
                                                                    },
                                                                ))
                                                                .on_key_down(cx.listener(
                                                                    |this,
                                                                     ev: &KeyDownEvent,
                                                                     _,
                                                                     cx| {
                                                                        if is_activate_key(ev) {
                                                                            this.toggle_direct_only(
                                                                                cx,
                                                                            );
                                                                            cx.stop_propagation();
                                                                        }
                                                                    },
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .flex()
                                                                        .flex_col()
                                                                        .gap_0p5()
                                                                        .child(
                                                                            div()
                                                                                .text_xs()
                                                                                .font_weight(
                                                                                    FontWeight::MEDIUM,
                                                                                )
                                                                                .text_color(
                                                                                    p.fg_primary,
                                                                                )
                                                                                .child(
                                                                                    tr_text("Local / Direct only"),
                                                                                ),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .text_size(rems(11. / 16.))
                                                                                .text_color(
                                                                                    p.fg_muted,
                                                                                )
                                                                                .child(
                                                                                    tr_text("Never use relays — direct P2P only"),
                                                                                ),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .w(px(34.))
                                                                        .h(px(18.))
                                                                        .rounded(px(999.))
                                                                        .p(px(2.))
                                                                        .bg(if is_direct_only {
                                                                            p.accent_green
                                                                        } else {
                                                                            p.border_strong
                                                                        })
                                                                        .flex()
                                                                        .items_center()
                                                                        .when(
                                                                            is_direct_only,
                                                                            |el| el.justify_end(),
                                                                        )
                                                                        .when(
                                                                            !is_direct_only,
                                                                            |el| el.justify_start(),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .size(px(14.))
                                                                                .rounded_full()
                                                                                .bg(rgb(0xFFFFFF)),
                                                                        ),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .w_full()
                                                                .h(px(1.))
                                                                .bg(p.border_hairline),
                                                        )
                                                        // Atlify relay status page link
                                                        .child(
                                                            div()
                                                                .id("btn-relay-status")
                                                                .track_focus(&self.focus_for(
                                                                    "btn-relay-status",
                                                                    cx,
                                                                ))
                                                                .cursor_pointer()
                                                                .px_3p5()
                                                                .py_2p5()
                                                                .border_1()
                                                                .border_color(
                                                                    gpui_kit::transparent_black(),
                                                                )
                                                                .hover(move |s| {
                                                                    s.bg(p.bg_surface_hover)
                                                                })
                                                                .focus_visible(focus_ring(p))
                                                                .flex()
                                                                .items_center()
                                                                .justify_between()
                                                                .gap_3()
                                                                .on_click(cx.listener(
                                                                    |_, ev: &ClickEvent, _, cx| {
                                                                        if ev.standard_click() {
                                                                            cx.open_url(
                                                                                skriv_sync::ATLIFY_STATUS_URL,
                                                                            );
                                                                        }
                                                                    },
                                                                ))
                                                                .on_key_down(cx.listener(
                                                                    |_,
                                                                     ev: &KeyDownEvent,
                                                                     _,
                                                                     cx| {
                                                                        if is_activate_key(ev) {
                                                                            cx.open_url(
                                                                                skriv_sync::ATLIFY_STATUS_URL,
                                                                            );
                                                                            cx.stop_propagation();
                                                                        }
                                                                    },
                                                                ))
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .flex_col()
                                                                        .gap_0p5()
                                                                        .child(
                                                                            div()
                                                                                .text_xs()
                                                                                .font_weight(
                                                                                    FontWeight::MEDIUM,
                                                                                )
                                                                                .text_color(
                                                                                    p.fg_primary,
                                                                                )
                                                                                .child(
                                                                                    tr_text("Relay status"),
                                                                                ),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .font_family(
                                                                                    MONO_FONT_FAMILY,
                                                                                )
                                                                                .text_size(rems(
                                                                                    10.5 / 16.,
                                                                                ))
                                                                                .text_color(
                                                                                    p.fg_muted,
                                                                                )
                                                                                .child(
                                                                                    "status.atlify.com",
                                                                                ),
                                                                        ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_center()
                                                                        .gap_1p5()
                                                                        .child(
                                                                            div()
                                                                                .size(px(7.))
                                                                                .rounded_full()
                                                                                .bg(p.accent_green),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .text_xs()
                                                                                .text_color(
                                                                                    p.fg_secondary,
                                                                                )
                                                                                .child(tr_text("Open ↗")),
                                                                        ),
                                                                ),
                                                        ),
                                                ),
                                        )
                                        // Pairing flow ONLY shown when not yet paired
                                        .when(!paired, |el| {
                                            el.child(
                                                div()
                                                    .p_3p5()
                                                    .rounded(px(10.))
                                                    .bg(p.bg_canvas)
                                                    .border_1()
                                                    .border_color(p.border_hairline)
                                                    .flex()
                                                    .flex_col()
                                                    .gap_3()
                                                    .child(
                                                        div()
                                                            .w_full()
                                                            .flex()
                                                            .flex_col()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .p_3()
                                                                    .rounded(px(12.))
                                                                    .bg(rgb(0xFFFFFF))
                                                                    .size(px(356.))
                                                                    .flex()
                                                                    .items_center()
                                                                    .justify_center()
                                                                    .children(if let Some(ref qr) =
                                                                        self.qr_code_path
                                                                    {
                                                                        let qr_zoom = qr.clone();
                                                                        vec![div()
                                                                            .id("qr-settings-zoom")
                                                                            .cursor_pointer()
                                                                            .tooltip(tip(tr_text(
                                                                                "Click to enlarge QR",
                                                                            )))
                                                                            .on_click(cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.lightbox_path =
                                                                                        Some(qr_zoom.clone());
                                                                                    cx.notify();
                                                                                },
                                                                            ))
                                                                            .child(
                                                                                img(qr.clone())
                                                                                    .size(px(332.))
                                                                                    .object_fit(
                                                                                        ObjectFit::Contain,
                                                                                    ),
                                                                            )
                                                                            .into_any_element()]
                                                                    } else {
                                                                        vec![div()
                                                                            .text_xs()
                                                                            .text_color(rgb(
                                                                                0x444444,
                                                                            ))
                                                                            .child(tr_text("Generating QR…"))
                                                                            .into_any_element()]
                                                                    }),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_xs()
                                                                    .text_color(p.fg_muted)
                                                                    .child(
                                                                        tr_text("Scan in Skriv on Kompakt → Desktop Sync"),
                                                                    ),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div().flex_1().child(
                                                                    Input::new(&self.ticket_input)
                                                                        .small()
                                                                        .h(self.sp(32.)),
                                                                ),
                                                            )
                                                            .child(
                                                                Button::new("btn-pair-go")
                                                                    .small()
                                                                    .primary()
                                                                    .h(self.sp(32.))
                                                                    .disabled(self.pairing_busy)
                                                                    .label(if self.pairing_busy {
                                                                        tr_text("Pairing…")
                                                                    } else {
                                                                        tr_text("Pair")
                                                                    })
                                                                    .on_click(cx.listener(
                                                                        |this, _, window, cx| {
                                                                            this.start_pairing(
                                                                                window, cx,
                                                                            );
                                                                        },
                                                                    )),
                                                            ),
                                                    ),
                                            )
                                        })
                                        // Quiet footer with version & clickable short ID
                                        .child(
                                            div()
                                                .px_1()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .child(
                                                            div()
                                                                .id("settings-github-link")
                                                                .track_focus(&self.focus_for(
                                                                    "settings-github-link",
                                                                    cx,
                                                                ))
                                                                .cursor_pointer()
                                                                .size(px(22.))
                                                                .rounded(px(5.))
                                                                .border_1()
                                                                .border_color(
                                                                    gpui_kit::transparent_black(),
                                                                )
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .hover(move |s| {
                                                                    s.bg(p.bg_surface_hover)
                                                                })
                                                                .focus_visible(focus_ring(p))
                                                                .tooltip(tip(
                                                                    "GitHub (kongeskog/skriv)",
                                                                ))
                                                                .on_click(cx.listener(
                                                                    |_, ev: &ClickEvent, _, cx| {
                                                                        if ev.standard_click() {
                                                                            cx.open_url("https://github.com/kongeskog/skriv");
                                                                        }
                                                                    },
                                                                ))
                                                                .on_key_down(cx.listener(
                                                                    |_,
                                                                     ev: &KeyDownEvent,
                                                                     _,
                                                                     cx| {
                                                                        if is_activate_key(ev) {
                                                                            cx.open_url("https://github.com/kongeskog/skriv");
                                                                            cx.stop_propagation();
                                                                        }
                                                                    },
                                                                ))
                                                                .child(icons::github(
                                                                    13.,
                                                                    p.fg_muted,
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .id("settings-version-notes")
                                                                .track_focus(&self.focus_for(
                                                                    "settings-version-notes",
                                                                    cx,
                                                                ))
                                                                .cursor_pointer()
                                                                .px_1p5()
                                                                .py_0p5()
                                                                .rounded(px(4.))
                                                                .border_1()
                                                                .border_color(
                                                                    gpui_kit::transparent_black(),
                                                                )
                                                                .hover(move |s| {
                                                                    s.bg(p.bg_surface_hover)
                                                                        .text_color(p.fg_primary)
                                                                })
                                                                .focus_visible(focus_ring(p))
                                                                .tooltip(tip_string(tr_fmt(
                                                                    "View v{} release notes",
                                                                    &[&env!("CARGO_PKG_VERSION")],
                                                                )))
                                                                .font_family(MONO_FONT_FAMILY)
                                                                .text_size(rems(10.5 / 16.))
                                                                .text_color(p.fg_muted)
                                                                .on_click(cx.listener(
                                                                    |_, ev: &ClickEvent, _, cx| {
                                                                        if ev.standard_click() {
                                                                            cx.open_url(concat!(
                                                                                "https://github.com/kongeskog/skriv/releases/tag/v",
                                                                                env!("CARGO_PKG_VERSION")
                                                                            ));
                                                                        }
                                                                    },
                                                                ))
                                                                .on_key_down(cx.listener(
                                                                    |_,
                                                                     ev: &KeyDownEvent,
                                                                     _,
                                                                     cx| {
                                                                        if is_activate_key(ev) {
                                                                            cx.open_url(concat!(
                                                                                "https://github.com/kongeskog/skriv/releases/tag/v",
                                                                                env!("CARGO_PKG_VERSION")
                                                                            ));
                                                                            cx.stop_propagation();
                                                                        }
                                                                    },
                                                                ))
                                                                .child(concat!(
                                                                    "Skriv ",
                                                                    env!("CARGO_PKG_VERSION")
                                                                )),
                                                        ),
                                                )
                                                .child({
                                                    let id_copied = self.is_copied("copy-desktop-id");
                                                    div()
                                                        .id("copy-desktop-id")
                                                        .track_focus(&self.focus_for(
                                                            "copy-desktop-id",
                                                            cx,
                                                        ))
                                                        .cursor_pointer()
                                                        .px_1p5()
                                                        .py_0p5()
                                                        .rounded(px(4.))
                                                        .border_1()
                                                        .border_color(gpui_kit::transparent_black())
                                                        .hover(move |s| s.bg(p.bg_surface_hover))
                                                        .focus_visible(focus_ring(p))
                                                        .tooltip(tip(if id_copied {
                                                            tr_text("Copied")
                                                        } else {
                                                            tr_text("Click to copy desktop ID")
                                                        }))
                                                        .flex()
                                                        .items_center()
                                                        .gap_1()
                                                        .font_family(MONO_FONT_FAMILY)
                                                        .text_size(rems(10.5 / 16.))
                                                        .text_color(if id_copied {
                                                            p.accent_green
                                                        } else {
                                                            p.fg_muted
                                                        })
                                                        .on_click(cx.listener({
                                                            let id_copy = id_for_copy.clone();
                                                            move |this, _, _, cx| {
                                                                this.copy_text(
                                                                    id_copy.clone(),
                                                                    "copy-desktop-id",
                                                                    cx,
                                                                );
                                                            }
                                                        }))
                                                        .on_key_down(cx.listener(
                                                            move |this,
                                                                  ev: &KeyDownEvent,
                                                                  _,
                                                                  cx| {
                                                                if is_activate_key(ev) {
                                                                    this.copy_text(
                                                                        id_for_copy.clone(),
                                                                        "copy-desktop-id",
                                                                        cx,
                                                                    );
                                                                    cx.stop_propagation();
                                                                }
                                                            },
                                                        ))
                                                        .when(id_copied, |el| {
                                                            el.child(icons::check(
                                                                11.,
                                                                p.accent_green,
                                                            ))
                                                        })
                                                        .child(short_id)
                                                }),
                                        );
                Some(self.render_modal_shell(
                    "modal-backdrop",
                    tr_text("Settings"),
                    self.sp(if paired { 460. } else { 476. }),
                    body,
                    p,
                    cx,
                ))
            }
        }
    }
}

impl Render for SkrivDesktopApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(remote_draft) = self.pending_composer_draft.take() {
            self.suppress_draft_sync = true;
            self.composer_input.update(cx, |st, cx| {
                st.set_value(&remote_draft, window, cx);
            });
            self.suppress_draft_sync = false;
            self.check_timeline_resize = true;
        }
        if let Some(ix) = self.pending_scroll_item.take() {
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.scroll_item_to_center(ix);
                    cx.notify();
                });
            });
        } else if self.pending_scroll_bottom {
            self.pending_scroll_bottom = false;
            let weak = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = weak.update(cx, |this, cx| {
                    this.messages_scroll.scroll_to_bottom();
                    this.last_timeline_thread = this.selected_thread_id;
                    let h = f32::from(this.messages_scroll.bounds().size.height);
                    if h > 10.0 {
                        this.last_timeline_h = Some(h);
                    }
                    cx.notify();
                });
            });
        } else {
            self.sync_timeline_resize();
            if self.check_timeline_resize && !self.timeline_resize_scheduled {
                self.timeline_resize_scheduled = true;
                let weak = cx.entity().downgrade();
                window.on_next_frame(move |_, cx| {
                    let _ = weak.update(cx, |this, cx| {
                        this.check_timeline_resize = false;
                        this.timeline_resize_scheduled = false;
                        let shifted = this.sync_timeline_resize();
                        if shifted {
                            cx.notify();
                        }
                    });
                });
            }
        }

        let p = self.palette();
        let show_onboarding =
            matches!(self.connection, ConnectionState::Unpaired) && self.threads.is_empty();

        image_cache(self.image_cache.clone()).size_full().child(
            div()
                .track_focus(&self.focus_handle)
                .relative()
                .flex()
                .flex_col()
                .size_full()
                .bg(p.bg_canvas)
                .text_color(p.fg_primary)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if this.dismiss_popovers() {
                            cx.notify();
                        }
                    }),
                )
                .child(self.render_title_bar(window, cx))
                .child(if show_onboarding {
                    self.render_unpaired_onboarding(cx).into_any_element()
                } else {
                    div()
                        .flex_1()
                        .flex()
                        .min_h_0()
                        .child(self.render_sidebar(cx))
                        .child(if self.composing_new {
                            self.render_new_message_pane(cx).into_any_element()
                        } else {
                            self.render_thread_pane(cx).into_any_element()
                        })
                        .into_any_element()
                })
                .children(self.render_modal_overlay(cx))
                .when_some(
                    if self.modal_stack.is_empty() && self.banner_message.is_none() {
                        let avail_ver = self
                            .demo_update_ver
                            .clone()
                            .or_else(|| {
                                self.updater
                                    .read(cx)
                                    .available()
                                    .map(|r| r.version.to_string())
                            });
                        match self.effective_update_status(cx) {
                            UpdateStatus::Available(v)
                                if self.dismissed_update_ver.as_deref()
                                    != Some(v.to_string().as_str()) =>
                            {
                                Some((
                                    Some(v.to_string()),
                                    tr_fmt("Skriv v{} available", &[&v]),
                                    if updater::can_self_update() {
                                        Some((tr_text("Update"), true, false))
                                    } else {
                                        Some((tr_text("Download ↗"), false, false))
                                    },
                                    true,
                                ))
                            }
                            UpdateStatus::Downloading { downloaded, total } => {
                                let label = match updater::progress_percent(downloaded, total) {
                                    Some(pct) => {
                                        tr_fmt("Downloading update… {}%", &[&pct])
                                    }
                                    None => tr_text("Downloading update…").to_string(),
                                };
                                Some((
                                    avail_ver,
                                    label,
                                    Some((tr_text("Cancel"), false, false)),
                                    false,
                                ))
                            }
                            UpdateStatus::Installing => Some((
                                avail_ver,
                                tr_text("Verifying & installing…").to_string(),
                                Some((tr_text("Installing…"), false, true)),
                                false,
                            )),
                            UpdateStatus::Staged(v)
                                if self.dismissed_update_ver.as_deref()
                                    != Some(v.to_string().as_str()) =>
                            {
                                Some((
                                    Some(v.to_string()),
                                    tr_fmt("Skriv v{} ready", &[&v]),
                                    Some((tr_text("Restart"), true, false)),
                                    true,
                                ))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    },
                    |el, (ver_opt, title, action, show_notes_and_dismiss)| {
                        el.child(
                            deferred(
                                div()
                                    .id("floating-update-pill")
                                    .absolute()
                                    .top(px(46.))
                                    .right(px(16.))
                                    .px_3()
                                    .py_2()
                                    .rounded(px(9.))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_strong)
                                    .shadow_md()
                                    .occlude()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .flex()
                                    .items_center()
                                    .gap_2p5()
                                    .child(
                                        div()
                                            .size(px(7.))
                                            .rounded_full()
                                            .bg(p.accent_green)
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.fg_primary)
                                            .child(title),
                                    )
                                    .when_some(action, |pill, (lbl, primary, disabled)| {
                                        pill.child(self.render_update_action_button(
                                            "btn-toast-update",
                                            lbl,
                                            primary,
                                            disabled,
                                            cx,
                                        ))
                                    })
                                    .when(show_notes_and_dismiss, |pill| {
                                        let ver_dismiss = ver_opt.clone();
                                        pill.child(
                                            div()
                                                .id("btn-toast-update-notes")
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(p.fg_muted)
                                                .hover(move |s| s.text_color(p.fg_primary))
                                                .on_click(cx.listener(
                                                    |this, ev: &ClickEvent, _, cx| {
                                                        if ev.standard_click() {
                                                            this.open_update_release_page(cx);
                                                        }
                                                    },
                                                ))
                                                .child(tr_text("Notes ↗")),
                                        )
                                        .when_some(ver_dismiss, |pill, vd| {
                                            pill.child(
                                                div()
                                                    .id("btn-toast-update-dismiss")
                                                    .cursor_pointer()
                                                    .size(px(20.))
                                                    .rounded(px(5.))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .hover(move |s| s.bg(p.bg_surface_hover))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.dismissed_update_ver =
                                                                Some(vd.clone());
                                                            cx.notify();
                                                        },
                                                    ))
                                                    .child(icons::x(12., p.fg_muted)),
                                            )
                                        })
                                    }),
                            )
                            .with_priority(LAYER_TOAST),
                        )
                    },
                )
                .when_some(self.banner_message.clone(), |el, (msg, is_err)| {
                    el.child(
                        deferred(
                            div()
                                .id("floating-toast")
                                .absolute()
                                .top(px(46.))
                                .right(px(16.))
                                .max_w(px(360.))
                                .px_3()
                                .py_2()
                                .rounded(px(9.))
                                .bg(if is_err { p.err_banner_bg } else { p.bg_surface })
                                .border_1()
                                .border_color(if is_err { p.accent_red } else { p.border_strong })
                                .shadow_md()
                                .occlude()
                                .flex()
                                .items_center()
                                .gap_2p5()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(if is_err { p.accent_red } else { p.accent_blue })
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if is_err {
                                            p.accent_red
                                        } else {
                                            p.fg_primary
                                        })
                                        .child(msg),
                                )
                                .child(
                                    div()
                                        .id("dismiss-banner")
                                        .cursor_pointer()
                                        .size(px(20.))
                                        .rounded(px(5.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .hover(move |s| s.bg(p.bg_surface_hover))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.banner_message = None;
                                            cx.notify();
                                        }))
                                        .child(icons::x(12., p.fg_muted)),
                                ),
                        )
                        .with_priority(LAYER_TOAST),
                    )
                }),
        )
    }
}

fn notification_body_for_message(msg: &Message) -> String {
    let trimmed = msg.body.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Some(att) = msg.attachments.first() {
        if att.mime_type.starts_with("image/") {
            if msg.attachments.len() > 1 {
                return tr_fmt("Sent {} photos", &[&msg.attachments.len()]);
            }
            return tr_text("Sent a photo").to_string();
        }
        if let Some(ref name) = att.filename {
            return tr_fmt("Sent {}", &[name]);
        }
        return tr_text("Sent an attachment").to_string();
    }
    tr_text("New message").to_string()
}

fn format_phone_display(raw: &str) -> String {
    let trimmed = raw.trim();
    let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 10 {
        format!("({}) {}-{}", &digits[0..3], &digits[3..6], &digits[6..10])
    } else if digits.len() == 11 && digits.starts_with('1') {
        format!("+1 ({}) {}-{}", &digits[1..4], &digits[4..7], &digits[7..11])
    } else {
        trimmed.to_string()
    }
}

fn contact_initials(name: &str) -> String {
    let mut chars: Vec<char> = Vec::new();
    for word in name.split_whitespace() {
        if let Some(ch) = word.chars().find(|c| c.is_alphabetic()) {
            chars.push(ch.to_ascii_uppercase());
            if chars.len() == 2 {
                break;
            }
        }
    }
    if chars.is_empty() {
        "#".to_string()
    } else {
        chars.into_iter().collect()
    }
}

fn is_activate_key(ev: &KeyDownEvent) -> bool {
    !ev.keystroke.modifiers.control
        && !ev.keystroke.modifiers.platform
        && !ev.keystroke.modifiers.alt
        && matches!(ev.keystroke.key.as_str(), "enter" | "space")
}

fn focus_ring(p: PostPalette) -> impl FnOnce(StyleRefinement) -> StyleRefinement {
    move |s| s.border_color(p.accent_blue).bg(p.bg_surface_hover)
}

fn tip(label: &'static str) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| Tooltip::new(label).build(window, cx)
}

fn tip_string(label: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |window, cx| Tooltip::new(label.clone()).build(window, cx)
}

fn open_file_with_os(path: &Path) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(path).spawn()?;
        return Ok(());
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(path).spawn()?;
        return Ok(());
    }
}

fn reveal_file_in_folder(path: &Path) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn()?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .args(["-R", &path.to_string_lossy()])
            .spawn()?;
        return Ok(());
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        if let Some(parent) = path.parent() {
            std::process::Command::new("xdg-open").arg(parent).spawn()?;
        }
        return Ok(());
    }
}

/// Find merged, non-overlapping case-insensitive byte ranges for all whitespace-separated
/// tokens of `query` inside `text`.
fn find_multi_token_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let mut raw: Vec<std::ops::Range<usize>> = Vec::new();
    for tok in query.split_whitespace() {
        raw.extend(find_match_ranges(text, tok));
    }
    if raw.is_empty() {
        return raw;
    }
    raw.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<std::ops::Range<usize>> = Vec::with_capacity(raw.len());
    for r in raw {
        if let Some(last) = merged.last_mut() {
            if r.start <= last.end {
                last.end = last.end.max(r.end);
                continue;
            }
        }
        merged.push(r);
    }
    merged
}

/// Flatten newlines for single-line search snippets and shift the window around the first match
/// if it occurs deep inside a long message so the bold matched word is always visible.
fn excerpt_around_match(text: &str, query: &str) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    if query.trim().is_empty() {
        return flat;
    }
    let ranges = find_multi_token_ranges(&flat, query);
    let Some(first) = ranges.first() else {
        return flat;
    };
    let prefix_chars = flat[..first.start].chars().count();
    if prefix_chars <= 36 {
        return flat;
    }
    // Start ~22 characters before the first match on a clean char boundary
    let skip_chars = prefix_chars.saturating_sub(22);
    let byte_start = flat
        .char_indices()
        .nth(skip_chars)
        .map(|(i, _)| i)
        .unwrap_or(0);
    format!("…{}", flat[byte_start..].trim_start())
}

fn highlighted_inline_text(
    text: String,
    query: &str,
    style: HighlightStyle,
) -> AnyElement {
    if query.is_empty() {
        return text.into_any_element();
    }
    let ranges = find_multi_token_ranges(&text, query);
    if ranges.is_empty() {
        return text.into_any_element();
    }
    StyledText::new(text)
        .with_highlights(ranges.into_iter().map(move |r| (r, style)))
        .into_any_element()
}

/// Find all non-overlapping case-insensitive byte ranges of `query` inside `text`,
/// guaranteed to fall on valid UTF-8 character boundaries of `text`.
fn find_match_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let q_chars: Vec<char> = query.to_lowercase().chars().collect();
    if q_chars.is_empty() {
        return Vec::new();
    }
    let mut lowered_chars: Vec<char> = Vec::with_capacity(text.len());
    let mut char_to_orig_start: Vec<usize> = Vec::with_capacity(text.len());
    let mut char_to_orig_end: Vec<usize> = Vec::with_capacity(text.len());
    for (byte_idx, ch) in text.char_indices() {
        let byte_end = byte_idx + ch.len_utf8();
        for lc in ch.to_lowercase() {
            lowered_chars.push(lc);
            char_to_orig_start.push(byte_idx);
            char_to_orig_end.push(byte_end);
        }
    }
    let qlen = q_chars.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + qlen <= lowered_chars.len() {
        if lowered_chars[i..i + qlen] == q_chars[..] {
            let start = char_to_orig_start[i];
            let end = char_to_orig_end[i + qlen - 1];
            if start < end && text.is_char_boundary(start) && text.is_char_boundary(end) {
                out.push(start..end);
            }
            i += qlen;
        } else {
            i += 1;
        }
    }
    out
}

fn selectable_plain(id: impl Into<ElementId>, text: &str) -> TextView {
    TextView::markdown(id, escape_markdown_plain(text))
        .selectable(true)
        .style(TextViewStyle::default().paragraph_gap(rems(0.0)))
}

fn selectable_message_html(
    id: impl Into<ElementId>,
    text: &str,
    match_ranges: &[std::ops::Range<usize>],
    text_fg: Hsla,
    match_color: Hsla,
    p: PostPalette,
    dark_mode: bool,
    allow_links: bool,
) -> gpui_kit::base::TextView {
    let html = format_message_html(text, match_ranges);
    let style = gpui_kit::base::TextViewStyle::default()
        .with_foreground(text_fg)
        .with_link(p.accent_blue)
        .with_selection(p.accent_blue.alpha(0.32))
        .with_paragraph_gap(rems(0.0))
        .with_dark(dark_mode)
        .with_strong(HighlightStyle {
            color: Some(match_color),
            font_weight: Some(FontWeight::NORMAL),
            ..Default::default()
        });
    gpui_kit::base::TextView::html(id, html)
        .selectable(true)
        .on_link_click(move |url, ev, _, cx| {
            if allow_links && ev.standard_click() {
                cx.open_url(url);
            }
        })
        .style(style)
}

fn push_escaped_html(out: &mut String, s: &str) {
    for ch in s.chars() {
        match ch {
            '\r' => {}
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

fn find_url_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let mut urls = Vec::new();
    let mut pos = 0usize;
    while pos < text.len() {
        let rest = &text[pos..];
        let next_https = rest.find("https://");
        let next_http = rest.find("http://");
        let rel = match (next_https, next_http) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => break,
        };
        let start = pos + rel;
        let tail = &text[start..];
        let raw_len = tail
            .find(|c: char| c.is_whitespace())
            .unwrap_or(tail.len());
        let raw = &tail[..raw_len];
        let clean = raw.trim_end_matches(|c: char| matches!(c, '.' | ',' | ')' | '!' | '?'));
        let end = start + clean.len();
        if end > start {
            urls.push(start..end);
        }
        pos = start + raw_len.max(1);
    }
    urls
}

fn emit_html_with_matches(
    out: &mut String,
    text: &str,
    range: std::ops::Range<usize>,
    match_ranges: &[std::ops::Range<usize>],
) {
    let mut cur = range.start;
    for mr in match_ranges {
        if mr.end <= cur {
            continue;
        }
        if mr.start >= range.end {
            break;
        }
        let m_start = mr.start.max(cur);
        let m_end = mr.end.min(range.end);
        if m_start > cur {
            emit_html_lines(out, &text[cur..m_start], false);
        }
        if m_end > m_start {
            emit_html_lines(out, &text[m_start..m_end], true);
        }
        cur = m_end;
    }
    if cur < range.end {
        emit_html_lines(out, &text[cur..range.end], false);
    }
}

fn emit_html_lines(out: &mut String, slice: &str, strong: bool) {
    for (idx, part) in slice.split('\n').enumerate() {
        if idx > 0 {
            out.push_str("<br>");
        }
        if !part.is_empty() {
            if strong {
                out.push_str("<strong>");
                push_escaped_html(out, part);
                out.push_str("</strong>");
            } else {
                push_escaped_html(out, part);
            }
        }
    }
}

/// Renders an SMS/MMS message body as `<p>…</p>` HTML with `<br>` line breaks,
/// clickable `<a>` links, and `<strong>` search-match spans (styled color-only with
/// normal font weight so toggling/fading highlights causes literally 0px layout shift).
fn format_message_html(text: &str, match_ranges: &[std::ops::Range<usize>]) -> String {
    let urls = find_url_ranges(text);
    let mut out = String::with_capacity(text.len() + 32);
    out.push_str("<p>");
    let mut cur = 0usize;
    for u in urls {
        if u.start > cur {
            emit_html_with_matches(&mut out, text, cur..u.start, match_ranges);
        }
        out.push_str("<a href=\"");
        push_escaped_html(&mut out, &text[u.start..u.end]);
        out.push_str("\">");
        emit_html_with_matches(&mut out, text, u.start..u.end, match_ranges);
        out.push_str("</a>");
        cur = u.end;
    }
    if cur < text.len() {
        emit_html_with_matches(&mut out, text, cur..text.len(), match_ranges);
    }
    out.push_str("</p>");
    out
}

fn escape_markdown_plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for ch in s.chars() {
        match ch {
            '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '>' | '#' | '~' | '|' => {
                out.push('\\');
                out.push(ch);
            }
            '\n' => out.push_str("  \n"),
            _ => out.push(ch),
        }
    }
    out
}

fn same_burst(a: &Message, b: &Message, _is_group: bool) -> bool {
    if a.incoming != b.incoming {
        return false;
    }
    if a.incoming && a.sender != b.sender {
        return false;
    }
    let gap = b.timestamp_ms - a.timestamp_ms;
    (0..=BURST_WINDOW_MS).contains(&gap)
}

fn is_image_path(path: &Path) -> bool {
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
    )
}

fn fit_image_box((w, h): (f32, f32), max_w: f32, max_h: f32) -> (f32, f32) {
    if w <= 0.0 || h <= 0.0 {
        return (max_w.min(240.0), max_h.min(180.0));
    }
    let scale = (max_w / w).min(max_h / h).min(1.0);
    let dw = (w * scale).round().clamp(48.0, max_w);
    let dh = (h * scale).round().clamp(48.0, max_h);
    (dw, dh)
}

fn load_png_bytes_for_clipboard(path: &Path) -> anyhow::Result<Vec<u8>> {
    let raw = std::fs::read(path)?;
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        return Ok(raw);
    }
    let decoded = image::load_from_memory(&raw)?;
    let mut buf = std::io::Cursor::new(Vec::new());
    decoded.write_to(&mut buf, image::ImageFormat::Png)?;
    Ok(buf.into_inner())
}

fn save_clipboard_image(img: &Image, paste_dir: &Path) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(paste_dir)?;
    let ts = skriv_sync::now_ms();
    match img.format {
        ImageFormat::Png => {
            let p = paste_dir.join(format!("paste-{ts}.png"));
            std::fs::write(&p, img.bytes())?;
            Ok(p)
        }
        ImageFormat::Jpeg => {
            let p = paste_dir.join(format!("paste-{ts}.jpg"));
            std::fs::write(&p, img.bytes())?;
            Ok(p)
        }
        ImageFormat::Gif => {
            let p = paste_dir.join(format!("paste-{ts}.gif"));
            std::fs::write(&p, img.bytes())?;
            Ok(p)
        }
        ImageFormat::Webp => {
            let p = paste_dir.join(format!("paste-{ts}.webp"));
            std::fs::write(&p, img.bytes())?;
            Ok(p)
        }
        _ => {
            // Windows Snipping Tool / PrintScreen provides CF_DIB (BMP); re-encode cleanly to PNG for MMS
            let decoded = image::load_from_memory(img.bytes())?;
            let p = paste_dir.join(format!("paste-{ts}.png"));
            decoded.save(&p)?;
            Ok(p)
        }
    }
}

fn default_device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "Windows Desktop".into())
}

fn format_short_time(ts_ms: i64) -> String {
    if ts_ms <= 0 {
        return String::new();
    }
    let Some(dt) = Local.timestamp_millis_opt(ts_ms).single() else {
        return String::new();
    };
    let now = Local::now();
    if dt.date_naive() == now.date_naive() {
        dt.format("%H:%M").to_string()
    } else if crate::i18n::lang() == Lang::De {
        dt.format("%d.%m.").to_string()
    } else {
        dt.format("%b %d").to_string()
    }
}

fn format_clock(ts_ms: i64) -> String {
    Local
        .timestamp_millis_opt(ts_ms)
        .single()
        .map(|dt| dt.format("%H:%M").to_string())
        .unwrap_or_default()
}

fn format_date_header(ts_ms: i64) -> String {
    let Some(dt) = Local.timestamp_millis_opt(ts_ms).single() else {
        return String::new();
    };
    let today = Local::now().date_naive();
    let d = dt.date_naive();
    if d == today {
        tr_text("Today").to_string()
    } else if d == today - ChronoDuration::days(1) {
        tr_text("Yesterday").to_string()
    } else if crate::i18n::lang() == Lang::De {
        dt.format("%d.%m.%Y").to_string()
    } else {
        dt.format("%a, %b %d").to_string()
    }
}

fn render_qr_png(ticket: &str, data_dir: &Path) -> anyhow::Result<PathBuf> {
    use image::{GrayImage, Luma};
    use qrcode::{Color, EcLevel, QrCode};

    // Low error correction produces larger, chunkier modules that fixed-focus cameras lock onto faster.
    let code = QrCode::with_error_correction_level(ticket.as_bytes(), EcLevel::L)?;
    let modules = code.width();
    let quiet = 4usize;
    let total = modules + quiet * 2;
    let scale = (680 / total).max(8);
    let side = (total * scale) as u32;

    let mut img = GrayImage::from_pixel(side, side, Luma([255u8]));
    for y in 0..modules {
        for x in 0..modules {
            if code[(x, y)] == Color::Dark {
                let px0 = ((x + quiet) * scale) as u32;
                let py0 = ((y + quiet) * scale) as u32;
                for dy in 0..scale as u32 {
                    for dx in 0..scale as u32 {
                        img.put_pixel(px0 + dx, py0 + dy, Luma([0u8]));
                    }
                }
            }
        }
    }
    let path = data_dir.join(format!("pair-qr-{}.png", skriv_sync::now_ms()));
    if let Ok(entries) = std::fs::read_dir(data_dir) {
        for entry in entries.flatten() {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("pair-qr-"))
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }
    img.save(&path)?;
    Ok(path)
}

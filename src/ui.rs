//! Retained native browser chrome; page rendering belongs to the engine adapter.
use appcore::viewkit::theme::component_metrics::web_toolbar as ui_size;
mod library;
use crate::{
    browser::{Browser, DownloadState, Entry, SearchProvider},
    engine::{Command, Engine, Security, TabId},
};
use appcore::localization::Language;
use appcore::prelude::*;
use appcore::viewkit::{
    event::{EventContext, EventResult, ViewEvent},
    platform::PointerButton,
    view::{Constraints, MeasureContext, PaintContext},
};
use appcore::window::{TitleBar, drag_region};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    rc::Rc,
};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Action {
    New,
    Close(TabId),
    Reopen,
    Navigate,
    EditAddress,
    Open(String),
    Back,
    Forward,
    Reload,
    Stop,
    Bookmark,
    Bookmarks,
    History,
    ClosePanel,
    ClearHistory,
    RemoveBookmark(String),
    Duplicate,
    Pin,
    Move(i8),
    ClosePeers(bool),
    SelectTab(TabId),
    ReadingList,
    ToggleReading,
    RemoveReading(String),
    Tabs,
    Downloads,
    Settings,
    Quit,
    AddBookmark,
    EditBookmark(String),
    SaveBookmark,
    SearchProvider(u8),
    ToggleRestore,
    Find,
    FindNext(bool),
    CloseFind,
    Reader,
    Print,
    Zoom(i16),
    AcceptDownload(u64),
    CancelDownload(u64),
    ClearDownloads,
    NewGroup,
    CreateGroup,
    SelectGroup(String),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    None,
    Bookmarks,
    History,
    ReadingList,
    Tabs,
    Downloads,
    Settings,
    BookmarkEditor,
    GroupEditor,
}
type Pending = Rc<RefCell<VecDeque<Action>>>;
fn enqueue(pending: &Pending, action: Action) {
    pending.borrow_mut().push_back(action);
}

struct Core {
    language: Language,
    browser: RefCell<Browser>,
    engine: RefCell<Box<dyn Engine>>,
    pending: Pending,
    selected: State<usize>,
    tabs: TabsInteractionState,
    tab_scroll: ScrollState,
    address: Rc<TextField>,
    address_state: TextFieldInteractionState,
    focus_address: Cell<bool>,
    editing_address: Cell<bool>,
    address_bounds: Cell<Option<Rect>>,
    address_ready: Cell<Option<Rect>>,
    content_bounds: Cell<Option<Rect>>,
    buttons: RefCell<BTreeMap<Action, ButtonInteractionState>>,
    icons: RefCell<BTreeMap<Action, IconButtonInteractionState>>,
    rows: RefCell<BTreeMap<String, ButtonInteractionState>>,
    menu: RefCell<Option<(String, Rc<MenuButton>)>>,
    tab_menu: RefCell<Option<(String, Rc<MenuButton>)>>,
    tab_context: RefCell<Option<(u64, TabId, Vec<Option<Action>>)>>,
    last_reveal: Cell<Option<(TabId, u32, usize, bool)>>,
    panel: Cell<Panel>,
    panel_scroll: ScrollState,
    suggestions_scroll: ScrollState,
    panel_toolbar: ActionToolbarState<Action>,
    feedback: RefCell<Option<String>>,
    storage_error: RefCell<Option<String>>,
    library_query: TextFieldInteractionState,
    bookmark_title: TextFieldInteractionState,
    bookmark_url: TextFieldInteractionState,
    bookmark_original: RefCell<Option<String>>,
    find_text: TextFieldInteractionState,
    finding: Cell<bool>,
    next_find: Cell<u64>,
    find_focus: Cell<bool>,
    find_ready: Cell<Option<Rect>>,
    store: RefCell<Option<crate::store::Store>>,
    save_at: Cell<Option<std::time::Instant>>,
}
impl Core {
    fn button(&self, label: &str, symbol: Option<SymbolName>, action: Action) -> Button {
        let interaction = self
            .buttons
            .borrow_mut()
            .entry(action.clone())
            .or_default()
            .clone();
        let pending = self.pending.clone();
        let mut button = Button::with_interaction_and_label(interaction, label)
            .size(ButtonSize::Small)
            .style(ButtonStyle::Ghost)
            .on_click(move || enqueue(&pending, action.clone()));
        if let Some(symbol) = symbol {
            button = button.leading_symbol(symbol);
        }
        button
    }
    fn icon(&self, label: &str, symbol: SymbolName, action: Action) -> Button {
        self.button("", Some(symbol), action)
            .accessibility_label(label)
    }
    fn navigation_icon(&self, label: &str, symbol: SymbolName, action: Action) -> IconButton {
        let interaction = self
            .icons
            .borrow_mut()
            .entry(action.clone())
            .or_default()
            .clone();
        let pending = self.pending.clone();
        IconButton::with_interaction(symbol, interaction)
            .size(ButtonSize::Small)
            .accessibility_label(label)
            .on_click(move || enqueue(&pending, action.clone()))
    }
    fn more(&self) -> Rc<MenuButton> {
        let b = self.browser.borrow();
        let features = self.engine.borrow().features();
        let connected = self.engine.borrow().available();
        let document = b.document_id() != 0;
        let key = format!(
            "{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
            b.can_reopen(),
            b.tab().id,
            b.tab().pinned,
            b.tabs.len(),
            b.active,
            b.tab().zoom,
            connected,
            features.find,
            features.zoom,
            document,
            features.reader,
            features.printing,
            b.tab().can_back,
            b.tab().can_forward,
            b.tab().loading,
            !b.tab().draft.is_empty(),
        );
        if let Some((old, menu)) = self.menu.borrow().as_ref() {
            if old == &key {
                return menu.clone();
            }
        }
        let mut menu = MenuButton::new(self.language.text("More", "その他の操作"), SymbolName::More);
        for (label, action, enabled) in [
            (self.language.text("New Tab", "新しいタブ"), Action::New, true),
            (self.language.text("Reopen Closed Tab", "閉じたタブを開き直す"), Action::Reopen, b.can_reopen()),
            (self.language.text("Show All Tabs", "すべてのタブを表示"), Action::Tabs, true),
            (self.language.text("Bookmarks", "ブックマーク"), Action::Bookmarks, true),
            (self.language.text("Add Bookmark…", "ブックマークを追加…"), Action::AddBookmark, true),
            (self.language.text("Reading List", "リーディングリスト"), Action::ReadingList, true),
            (self.language.text("History", "履歴"), Action::History, true),
            (self.language.text("Downloads", "ダウンロード"), Action::Downloads, true),
            (
                self.language.text("Find on Page…", "ページ内を検索…"),
                Action::Find,
                connected && features.find && document,
            ),
            (
                self.language.text("Zoom In", "拡大"),
                Action::Zoom(10),
                connected && features.zoom && document && b.tab().zoom < 300,
            ),
            (
                self.language.text("Zoom Out", "縮小"),
                Action::Zoom(-10),
                connected && features.zoom && document && b.tab().zoom > 50,
            ),
            (
                self.language.text("Actual Size", "実際のサイズ"),
                Action::Zoom(0),
                connected && features.zoom && document,
            ),
            (
                self.language.text("Show / Hide Reader", "リーダー表示を切り替える"),
                Action::Reader,
                connected && features.reader && document,
            ),
            (
                self.language.text("Print…", "印刷…"),
                Action::Print,
                connected && features.printing && document,
            ),
            (self.language.text("Browser Settings…", "ブラウザー設定…"), Action::Settings, true),
            (self.language.text("Back", "戻る"), Action::Back, connected && b.tab().can_back),
            (self.language.text("Forward", "進む"), Action::Forward, connected && b.tab().can_forward),
            if b.tab().loading {
                (self.language.text("Stop Loading", "読み込みを停止"), Action::Stop, connected)
            } else {
                (
                    self.language.text("Reload", "再読み込み"),
                    Action::Reload,
                    connected && !b.tab().draft.is_empty(),
                )
            },
            (self.language.text("Quit Terra", "Terra を終了"), Action::Quit, true),
        ] {
            if !enabled {
                menu = menu.disabled_option(label);
            } else {
                let pending = self.pending.clone();
                menu = menu.option(label, move || enqueue(&pending, action.clone()));
            }
        }
        let menu = Rc::new(menu);
        *self.menu.borrow_mut() = Some((key, menu.clone()));
        menu
    }
    fn schedule_save(&self) {
        if self.store.borrow().is_some() && self.save_at.get().is_none() {
            self.save_at.set(Some(
                std::time::Instant::now() + std::time::Duration::from_millis(500),
            ));
        }
    }
    fn persist(&self) {
        self.save_at.set(None);
        if let Some(store) = self.store.borrow_mut().as_mut() {
            match store.save(&self.browser.borrow()) {
                Ok(()) => {
                    self.storage_error.borrow_mut().take();
                }
                Err(error) => {
                    *self.storage_error.borrow_mut() = Some(format!("{}\n{error}", self.language.text("Changes not saved", "変更を保存できませんでした")))
                }
            }
        }
    }
    fn sync_address(&self) {
        let b = self.browser.borrow();
        self.selected.set_if_changed(b.tab().id as usize);
        self.address_state.set_value(b.tab().draft.clone());
    }
    fn focus_address(&self) {
        self.editing_address.set(true);
        self.address_bounds.set(None);
        self.focus_address.set(true);
        self.address_ready.set(None);
        self.address_state.set_focused(true);
        self.address_state
            .set_selection(0..self.address_state.value().len());
    }
    fn send(&self, command: Command) {
        if let Err(error) = self.engine.borrow_mut().send(command) {
            self.browser.borrow_mut().fail_current(error);
        }
    }
    fn lifecycle(&self, command: Command) {
        if self.engine.borrow().available() {
            self.send(command);
        }
    }
    fn poll(&self, context: &mut PaintContext<'_>) {
        for n in 0..64 {
            let event = self.engine.borrow_mut().poll();
            let Some(event) = event else { break };
            if let crate::engine::Event::FileOperationFailed { message } = event {
                *self.feedback.borrow_mut() = Some(message); context.request_redraw_at(std::time::Instant::now()); continue;
            }
            if let crate::engine::Event::OpenTabRequested {
                source,
                document,
                url,
                background,
                user_initiated,
            } = event
            {
                if self.browser.borrow().has_document(source, document) {
                    if user_initiated {
                        self.open_link_tab(source, &url, background);
                    } else {
                        *self.feedback.borrow_mut() = Some(self.language.text("Pop-up blocked.", "ポップアップをブロックしました。").into());
                    }
                }
                if n == 63 {
                    context.request_redraw_at(std::time::Instant::now());
                }
                continue;
            }
            if matches!(&event, crate::engine::Event::DownloadOffered { .. }) { self.panel.set(Panel::Downloads); }
            let editing = self
                .address_state
                .is_focused()
                .then(|| (self.browser.borrow().tab().id, self.address_state.value()));
            let committed = if let crate::engine::Event::Committed {
                tab, navigation, ..
            } = &event
            {
                Some((*tab, *navigation))
            } else {
                None
            };
            self.browser.borrow_mut().apply(event);
            if let Some((id, document)) = committed {
                let zoom = self
                    .browser
                    .borrow()
                    .tabs
                    .iter()
                    .find(|t| t.id == id && t.document.is_some() && t.navigation == document)
                    .map(|t| t.zoom);
                if let Some(percent) = zoom.filter(|z| *z != 100) {
                    if self.engine.borrow().features().zoom {
                        self.page_command(Command::SetZoom {
                            tab: id,
                            document,
                            percent,
                        });
                    }
                }
            }
            self.schedule_save();
            if let Some((id, draft)) = editing {
                if let Some(tab) = self
                    .browser
                    .borrow_mut()
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == id)
                {
                    tab.draft = draft;
                }
            }
            if !self.address_state.is_focused() {
                self.sync_address();
            }
            if n == 63 {
                context.request_redraw_at(std::time::Instant::now());
            }
        }
        if let Some(deadline) = self.engine.borrow().next_poll_at() {
            context.request_redraw_at(deadline);
        }
    }
    fn perform(&self, action: Action) {
        self.feedback.borrow_mut().take();
        self.schedule_save();
        if self.rows.borrow().len() > 2048 {
            self.rows.borrow_mut().clear();
        }
        if self.buttons.borrow().len() > 2048 {
            self.buttons.borrow_mut().retain(|action, _| {
                !matches!(
                    action,
                    Action::RemoveBookmark(_) | Action::RemoveReading(_) | Action::EditBookmark(_)
                )
            });
        }
        match action {
            Action::Quit => {
                self.persist();
                if self.store.borrow().is_none() || self.storage_error.borrow().is_none() {
                    appcore::request_quit();
                }
            }
            Action::New => {
                let result = self.browser.borrow_mut().new_tab();
                match result {
                    Ok(id) => {
                        self.lifecycle(Command::Create(id));
                        self.lifecycle(Command::Activate(id));
                        self.sync_address();
                        self.focus_address();
                    }
                    Err(e) => *self.feedback.borrow_mut() = Some(e),
                }
            }
            Action::Close(id) => {
                let (foreground, last) = {
                    let b = self.browser.borrow();
                    if !b.tabs.iter().any(|tab| tab.id == id) {
                        return;
                    }
                    (b.tab().id == id, b.tabs.len() == 1)
                };
                if foreground && self.finding.get() {
                    self.library_action(Action::CloseFind);
                }
                if let Err(e) = self.browser.borrow_mut().close(id) {
                    *self.feedback.borrow_mut() = Some(e);
                    return;
                }
                self.lifecycle(Command::Close(id));
                if foreground {
                    let active = self.browser.borrow().tab().id;
                    if last {
                        self.lifecycle(Command::Create(active));
                    }
                    self.activate_tab(active);
                    let blank = {
                        let b = self.browser.borrow();
                        let tab = b.tab();
                        tab.document.is_none() && !tab.loading && tab.error.is_none()
                    };
                    if blank {
                        self.focus_address();
                    }
                }
            }
            Action::Reopen => {
                let result = self.browser.borrow_mut().reopen();
                match result {
                    Ok(Some(url)) => {
                        let id = self.browser.borrow().tab().id;
                        self.lifecycle(Command::Create(id));
                        self.lifecycle(Command::Activate(id));
                        self.perform(Action::Open(url));
                    }
                    Ok(None) => {}
                    Err(e) => *self.feedback.borrow_mut() = Some(e),
                }
            }
            Action::Navigate => self.perform(Action::Open(self.address_state.value())),
            Action::EditAddress => self.focus_address(),
            Action::Open(url) => {
                let request = self.browser.borrow_mut().navigate(&url);
                match request {
                    Ok(command) => {
                        self.editing_address.set(false);
                        self.address_bounds.set(None);
                        self.address_state.set_focused(false);
                        self.focus_address.set(false);
                        self.address_ready.set(None);
                        self.send(command);
                        self.sync_address();
                    }
                    Err(e) => *self.feedback.borrow_mut() = Some(e),
                }
            }
            Action::Back | Action::Forward | Action::Reload => {
                if !self.engine.borrow().available() {
                    return;
                }
                let delta = if action == Action::Back {
                    -1
                } else if action == Action::Forward {
                    1
                } else {
                    0
                };
                let request = self.browser.borrow_mut().travel(delta);
                match request {
                    Ok(Some(command)) => self.send(command),
                    Ok(None) => {}
                    Err(e) => *self.feedback.borrow_mut() = Some(e),
                }
            }
            Action::Stop => {
                let command = self.browser.borrow_mut().stop();
                if let Some(command) = command {
                    self.send(command);
                }
            }
            Action::Bookmark => self.browser.borrow_mut().bookmark(),
            Action::Bookmarks | Action::History => {
                let panel = if action == Action::Bookmarks {
                    Panel::Bookmarks
                } else {
                    Panel::History
                };
                self.panel.set(if self.panel.get() == panel {
                    Panel::None
                } else {
                    panel
                });
                self.panel_scroll.reset();
            }
            Action::ClosePanel => self.panel.set(Panel::None),
            Action::ClearHistory => self.browser.borrow_mut().history.clear(),
            Action::RemoveBookmark(url) => {
                self.browser.borrow_mut().bookmarks.retain(|e| e.url != url)
            }
            other => self.library_action(other),
        }
    }
    fn drain(&self) {
        for _ in 0..32 {
            let action = self.pending.borrow_mut().pop_front();
            let Some(action) = action else { break };
            self.perform(action);
        }
    }
    // Both surfaces share the existing action queue and retained tab identities.
    fn finish_input(&self) -> bool {
        if self.editing_address.get() {
            let mut browser = self.browser.borrow_mut();
            let active = browser.active;
            browser.tabs[active].draft = self.address_state.value();
        }
        let selected = self
            .browser
            .borrow()
            .tabs
            .iter()
            .position(|tab| tab.id as usize == self.selected.get());
        if let Some(index) = selected {
            self.select(index);
        }
        let editing = self.editing_address.get();
        self.drain();
        !editing && self.editing_address.get()
    }
    fn select(&self, index: usize) {
        let valid = {
            let b = self.browser.borrow();
            index < b.tabs.len() && index != b.active
        };
        if valid && self.finding.get() {
            self.library_action(Action::CloseFind);
        }
        let id = {
            let mut b = self.browser.borrow_mut();
            if index >= b.tabs.len() || index == b.active {
                return;
            }
            b.active = index;
            b.tab().id
        };
        self.activate_tab(id);
    }
    fn activate_tab(&self, id: TabId) {
        self.lifecycle(Command::Activate(id));
        self.schedule_save();
        self.editing_address.set(false);
        self.address_bounds.set(None);
        self.address_state.set_focused(false);
        self.focus_address.set(false);
        self.address_ready.set(None);
        self.sync_address();
        let url = {
            let b = self.browser.borrow();
            let t = b.tab();
            if t.restore_pending && t.document.is_none() && !t.loading && t.error.is_none() {
                crate::browser::normalize_address(&t.draft).ok()
            } else {
                None
            }
        };
        if self.engine.borrow().available() {
            if let Some(url) = url {
                self.perform(Action::Open(url));
            }
        }
    }
}

#[derive(Clone)]
pub(crate) struct BrowserView {
    core: Rc<Core>,
}
impl BrowserView {
    pub(crate) fn first_frame_presented(&self) {
        let tab = self.core.browser.borrow().tab().id;
        self.core.engine.borrow_mut().first_frame_presented(tab);
    }

    /// Creates the retained browser UI with an explicitly supplied engine adapter.
    pub fn new(engine: Box<dyn Engine>) -> Self {
        Self::with_language(engine, Language::current())
    }

    fn with_language(engine: Box<dyn Engine>, language: Language) -> Self {
        let pending: Pending = Rc::new(RefCell::new(VecDeque::new()));
        let state = TextFieldInteractionState::new();
        let submit = pending.clone();
        let address = Rc::new(
            TextField::with_interaction(state.clone())
                .placeholder(language.text("Enter a website address", "Webサイトのアドレスを入力"))
                .bordered(false)
                .size(TextFieldSize::Medium)
                .on_submit(move || enqueue(&submit, Action::Navigate)),
        );
        let core = Rc::new(Core {
            language,
            browser: RefCell::new(Browser::new()),
            engine: RefCell::new(engine),
            pending,
            selected: State::new(1),
            tabs: TabsInteractionState::new(),
            tab_scroll: ScrollState::new(),
            address,
            address_state: state,
            focus_address: Cell::new(false),
            editing_address: Cell::new(false),
            address_bounds: Cell::new(None),
            address_ready: Cell::new(None),
            content_bounds: Cell::new(None),
            buttons: RefCell::new(BTreeMap::new()),
            icons: RefCell::new(BTreeMap::new()),
            rows: RefCell::new(BTreeMap::new()),
            menu: RefCell::new(None),
            tab_menu: RefCell::new(None),
            tab_context: RefCell::new(None),
            last_reveal: Cell::new(None),
            panel: Cell::new(Panel::None),
            panel_scroll: ScrollState::new(),
            suggestions_scroll: ScrollState::new(),
            panel_toolbar: ActionToolbarState::new(),
            feedback: RefCell::new(None),
            storage_error: RefCell::new(None),
            library_query: TextFieldInteractionState::new(),
            bookmark_title: TextFieldInteractionState::new(),
            bookmark_url: TextFieldInteractionState::new(),
            bookmark_original: RefCell::new(None),
            find_text: TextFieldInteractionState::new(),
            finding: Cell::new(false),
            next_find: Cell::new(1),
            find_focus: Cell::new(false),
            find_ready: Cell::new(None),
            store: RefCell::new(None),
            save_at: Cell::new(None),
        });
        core.lifecycle(Command::Create(1));
        core.lifecycle(Command::Activate(1));
        Self { core }
    }
    /// Loads per-user libraries/settings and restores uncommitted tab addresses.
    pub fn persistent(engine: Box<dyn Engine>) -> Self {
        let view = Self::new(engine);
        let result = crate::store::path()
            .and_then(|path| crate::store::Store::load(path, &mut view.core.browser.borrow_mut()));
        match result {
            Ok(store) => *view.core.store.borrow_mut() = Some(store),
            Err(error) => {
                *view.core.storage_error.borrow_mut() = Some(format!(
                    "{}\n{error}",
                    view.core.language.text(
                        "Browser data is unavailable. Changes cannot be saved.",
                        "ブラウザーのデータを読み込めないため、変更を保存できません。",
                    )
                ))
            }
        }
        let ids: Vec<_> = view
            .core
            .browser
            .borrow()
            .tabs
            .iter()
            .skip(1)
            .map(|t| t.id)
            .collect();
        for id in ids {
            view.core.lifecycle(Command::Create(id));
        }
        view.core
            .lifecycle(Command::Activate(view.core.browser.borrow().tab().id));
        view.core.sync_address();
        let url = view.core.browser.borrow().tab().draft.clone();
        if url.is_empty() || !view.core.engine.borrow().available() {
            view.core.focus_address();
        } else {
            view.core.perform(Action::Open(url));
        }
        view
    }
    /// Builds browser chrome in the protected custom title-bar area. The runtime
    /// reserves system controls and keeps this view alive across tab updates.
    pub(crate) fn titlebar(&self) -> TitleBar {
        TitleBar::new()
            .height(Theme::current().layout.top_bar_height.max(ui_size::MIN_HEIGHT))
            .background(RectangleColor::SubtleSurface)
            .separator(true)
            .center(drag_region(BrowserTitleBar(self.clone())).including_controls())
    }
    fn navigation(&self, width: f32, theme: &Theme) -> Padding<HStack> {
        let b = self.core.browser.borrow();
        let t = b.tab();
        let available = self.core.engine.borrow().available();
        let reload = if t.loading {
            self.core
                .navigation_icon(self.core.language.text("Stop Loading", "読み込みを停止"), SymbolName::X, Action::Stop)
        } else {
            self.core
                .navigation_icon(self.core.language.text("Reload", "再読み込み"), SymbolName::Refresh, Action::Reload)
                .enabled(available && !t.draft.is_empty())
        };
        let bookmarked = t
            .document
            .as_ref()
            .is_some_and(|d| b.bookmarks.iter().any(|e| e.url == d.url));
        Padding::symmetric(theme.spacing.small, 0.0).content(
            HStack::new()
                .alignment(StackAlignment::Center)
                .gap(StackGap::Small)
                .child(
                    self.core
                        .navigation_icon(self.core.language.text("Back", "戻る"), SymbolName::ArrowBackward, Action::Back)
                        .enabled(available && t.can_back)
                        .layout()
                        .flex_shrink(0.0),
                )
                .children(if width >= theme.layout.compact_form_control_width * 1.5 {
                    vec![
                        self.core
                            .navigation_icon(self.core.language.text("Forward", "進む"), SymbolName::ArrowForward, Action::Forward)
                            .enabled(available && t.can_forward)
                            .layout()
                            .flex_shrink(0.0),
                    ]
                } else {
                    vec![]
                })
                .children(if width >= theme.layout.compact_form_control_width * 2.0 {
                    vec![reload.layout().flex_shrink(0.0)]
                } else {
                    vec![]
                })
                .child(BrowserTabs(self.core.clone()).layout().flex_grow(1.0))
                .child(
                    self.core
                        .navigation_icon(self.core.language.text("New Tab (Ctrl+T)", "新しいタブ (Ctrl+T)"), SymbolName::Plus, Action::New)
                        .layout()
                        .flex_shrink(0.0),
                )
                .children(
                    if width
                        >= theme.layout.navigation_sidebar_width
                            + theme.layout.compact_form_control_width
                    {
                        vec![
                            self.core
                                .navigation_icon(
                                    if bookmarked {
                                        self.core.language.text("Remove Bookmark", "ブックマークを削除")
                                    } else {
                                        self.core.language.text("Bookmark Page", "このページをブックマーク")
                                    },
                                    if bookmarked {
                                        SymbolName::BookmarkFill
                                    } else {
                                        SymbolName::Bookmark
                                    },
                                    Action::Bookmark,
                                )
                                .enabled(t.document.is_some())
                                .layout()
                                .flex_shrink(0.0),
                            self.core
                                .navigation_icon(
                                    self.core.language.text("Downloads", "ダウンロード"),
                                    SymbolName::Download,
                                    Action::Downloads,
                                )
                                .layout()
                                .flex_shrink(0.0),
                        ]
                    } else {
                        vec![]
                    },
                )
                .child(self.core.more().layout().flex_shrink(0.0)),
        )
    }
    fn page(&self) -> Box<dyn View> {
        let b = self.core.browser.borrow();
        let tab = b.tab();
        if tab.error.is_none() && (tab.document.is_some() || tab.loading) {
            if let Some(page) = self.core.engine.borrow().page(tab.id) {
                return Box::new(Surface::pane().content(page));
            }
        }
        if tab.error.is_none() && tab.document.is_none() && !tab.loading {
            return Box::new(Surface::pane().content(VStack::new()));
        }
        let engine = self.core.engine.borrow();
        let (title, description) = if !engine.available() {
            let language = self.core.language;
            match engine.stop_reason() {
                Some(std::io::ErrorKind::OutOfMemory) => (
                    language.text("Not enough memory to open this page", "メモリが不足しています"),
                    language.text("Close other apps, then restart Terra.", "ほかのアプリを閉じてから、Terraを起動し直してください。").into(),
                ),
                Some(_) => (
                    language.text("The browsing engine stopped", "ブラウザーエンジンが停止しました"),
                    language.text("Restart Terra to open this page.", "ページを開くにはTerraを起動し直してください。").into(),
                ),
                None => (
                    language.text("Unable to Open Page", "ページを開けません"),
                    language.text("The browsing engine is not connected.", "ブラウザーエンジンに接続されていません。").into(),
                ),
            }
        } else if let Some(error) = &tab.error {
            (self.core.language.text("Unable to Open Page", "ページを開けません"), error.clone())
        } else if tab.document.is_some() || tab.loading {
            (
                self.core.language.text("Page View Unavailable", "ページを表示できません"),
                self.core.language.text("The engine has not supplied a page view.", "ブラウザーエンジンからページの表示を取得できませんでした。").into(),
            )
        } else {
            ("Terra", self.core.language.text("Enter a website address to get started.", "Webサイトのアドレスを入力してください。").into())
        };
        let mut content = VStack::new()
            .alignment(StackAlignment::Stretch)
            .gap(StackGap::Medium)
            .child(Text::styled(title, TextRole::TitleSmall))
            .child(Text::body(description).tone(TextTone::Secondary));
        if tab.error.is_some() && engine.available() {
            content = content.child(
                self.core.button(self.core.language.text("Try Again", "再試行"), None, Action::Navigate),
            );
        }
        Box::new(Scroll::vertical(ContentArea::pane(content)))
    }
    fn panel(&self) -> VStack {
        self.library_panel()
    }
    fn content(&self, theme: &Theme, width: f32) -> Surface<VStack> {
        let mut layout = VStack::new()
            .alignment(StackAlignment::Stretch)
            .gap(StackGap::None);
        if self.core.finding.get() {
            layout = layout.child(self.find_bar().layout().flex_shrink(0.0));
        }
        if self.core.browser.borrow().tab().loading {
            layout = layout.child(
                ProgressBar::new(self.core.browser.borrow().tab().progress)
                    .accessibility_label(self.core.language.text("Page loading progress", "ページの読み込み状況"))
                    .height(theme.spacing.extra_small)
                    .flex_shrink(0.0),
            );
        }
        if self.core.panel.get() == Panel::None {
            layout = layout.child(self.page().layout().flex_grow(1.0));
        } else if width
            < theme.layout.navigation_sidebar_width + theme.layout.compact_form_control_width
        {
            layout = layout.child(self.panel().layout().flex_grow(1.0));
        } else {
            layout = layout.child(
                NavigationSplitView::new(self.panel(), self.page())
                    .adaptive_sidebar(theme)
                    .minimum_detail_width(ui_size::DETAIL_MIN)
                    .sidebar_placement(SidebarPlacement::Trailing)
                    .layout()
                    .flex_grow(1.0),
            );
        }
        let b = self.core.browser.borrow();
        let security = match b.tab().security {
            Security::Secure => self.core.language.text("Secure connection", "安全な接続"),
            Security::Insecure => self.core.language.text("Connection is not secure", "安全な接続ではありません"),
            Security::Unknown if b.tab().loading => self.core.language.text("Connecting…", "接続中…"),
            Security::Unknown if b.tab().error.is_some() => self.core.language.text("Connection failed", "接続失敗"),
            // A committed scheme identifies the protocol, not certificate validity.
            Security::Unknown if b.tab().document.as_ref().is_some_and(|entry| entry.url.starts_with("https://")) =>
                self.core.language.text("HTTPS · Certificate details unavailable", "HTTPS · 証明書情報を取得できません"),
            Security::Unknown => self.core.language.text("Connection status unavailable", "接続情報なし"),
        };
        let status = self
            .core
            .feedback
            .borrow()
            .clone()
            .or_else(|| self.core.storage_error.borrow().clone())
            .unwrap_or_else(|| {
                if b.tab().zoom == 100 {
                    security.into()
                } else {
                    format!("{security} · {}%", b.tab().zoom)
                }
            });
        layout = layout.child(
            Surface::sidebar()
                .content(
                    Padding::symmetric(theme.spacing.large, 0.)
                        .content(Text::metadata(status).single_line(true)),
                )
                .height(theme.layout.status_bar_height)
                .flex_shrink(0.0),
        );
        Surface::app().content(layout)
    }
}
/// Shares the browser's retained interaction states with the normal body.
struct BrowserTitleBar(BrowserView);
impl View for BrowserTitleBar {
    fn measure(&self, c: Constraints, m: &mut MeasureContext<'_>) -> Size {
        c.constrain(Size::new(
            c.maximum.width,
            m.theme.layout.top_bar_height.max(ui_size::MIN_HEIGHT),
        ))
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        self.0.navigation(b.size.width, c.theme).paint(b, c);
        let popup = self.0.suggestions(
            self.0.core.content_bounds.get().unwrap_or(b),
            &mut MeasureContext {
                theme: c.theme,
                typography: c.typography,
                text_measurer: &mut *c.text_measurer,
            },
        );
        if let Some((bounds, popup)) = popup {
            popup.paint(bounds, c);
        }
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        // The caption receives input before the body. Apply a pending Ctrl+L /
        // selected-tab focus request before the first text/IME event reaches it.
        if !matches!(
            e,
            ViewEvent::PointerFocusRequested { .. }
                | ViewEvent::KeyboardFocusRequested { .. }
                | ViewEvent::FocusChanged { focused: false }
        ) {
            if let Some(target) = self.0.core.address_ready.take() {
                self.0.core.focus_address.set(false);
                self.0.core.address.handle_event(
                    target,
                    &ViewEvent::KeyboardFocusRequested {
                        bounds: Some(target),
                    },
                    c,
                );
                c.request_keyboard_focus(target);
            }
        }
        let navigation = self.0.navigation(b.size.width, c.theme());
        let result = navigation.handle_event(b, e, c);
        if self.0.core.finish_input() {
            navigation.handle_event(b, &ViewEvent::KeyboardFocusRequested { bounds: None }, c);
            self.0.core.address_state.set_focused(true);
        }
        if result.is_consumed() {
            c.request_redraw();
        }
        result
    }
}

struct BrowserTabs(Rc<Core>);
impl BrowserTabs {
    fn item_width(&self, available: f32, theme: &Theme) -> f32 {
        let count = self.0.browser.borrow().visible_tabs().len().max(1) as f32;
        if self.0.editing_address.get() {
            available
        } else {
            (available / count).max(theme.layout.tab_width.min(available))
        }
    }
    fn scroll(&self, available: f32, theme: &Theme) -> Scroll {
        let browser = self.0.browser.borrow();
        let mut tabs = Tabs::with_interaction(self.0.selected.binding(), self.0.tabs.clone())
            .compact_style()
            .close_on_hover(true)
            .item_width(self.item_width(available, theme))
            .accessibility_label(self.0.language.text("Browser tabs", "ブラウザーのタブ"));
        if self.0.editing_address.get() {
            tabs = tabs.selected_content(Address(self.0.clone()));
        } else {
            let pending = self.0.pending.clone();
            tabs = tabs.on_selected_activate(move || enqueue(&pending, Action::EditAddress));
        }
        for (index, tab) in browser.tabs.iter().enumerate() {
            if tab.group != browser.tab().group {
                continue;
            }
            if self.0.editing_address.get() && index != browser.active {
                continue;
            }
            let pending = self.0.pending.clone();
            let id = tab.id;
            let title = tab.title(self.0.language);
            let label = format!("{}{title}", if tab.pinned { "• " } else { "" });
            let close_label = match self.0.language {
                Language::English => format!("Close {title}"),
                Language::Japanese => format!("「{title}」を閉じる"),
            };
            tabs = tabs.closable_item_with_accessibility_label(id as usize, label, close_label, move || {
                enqueue(&pending, Action::Close(id))
            });
        }
        Scroll::new(self.0.tab_scroll.clone())
            .axis(ScrollAxis::Horizontal)
            .content(tabs)
    }
}
impl View for BrowserTabs {
    fn measure(&self, c: Constraints, m: &mut MeasureContext<'_>) -> Size {
        c.constrain(Size::new(c.maximum.width, m.theme.tabs.height))
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        if b.size.width <= 0.0 || b.size.height <= 0.0 {
            return;
        }
        let browser = self.0.browser.borrow();
        let key = (
            browser.tab().id,
            b.size.width.to_bits(),
            browser.tabs.len(),
            self.0.editing_address.get(),
        );
        if self.0.last_reveal.get() != Some(key) {
            let width = self.item_width(b.size.width, c.theme);
            let left = if self.0.editing_address.get() {
                0.0
            } else {
                browser
                    .visible_tabs()
                    .iter()
                    .position(|i| *i == browser.active)
                    .unwrap_or(0) as f32
                    * width
            };
            let offset = self.0.tab_scroll.offset_x();
            if left < offset {
                self.0.tab_scroll.set_offset(left, 0.0);
            } else if left + width > offset + b.size.width {
                self.0
                    .tab_scroll
                    .set_offset((left + width - b.size.width).max(0.0), 0.0);
            }
            self.0.last_reveal.set(Some(key));
        }
        drop(browser);
        self.scroll(b.size.width, c.theme).paint(b, c);
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        if let ViewEvent::PointerPressed {
            position,
            button: PointerButton::Secondary,
        } = e
        {
            if b.contains(*position) {
                let visible = self.0.browser.borrow().visible_tabs();
                let slot = ((position.x - b.origin.x + self.0.tab_scroll.offset_x())
                    / self.item_width(b.size.width, c.theme()))
                .floor() as usize;
                let index = if self.0.editing_address.get() {
                    Some(self.0.browser.borrow().active)
                } else {
                    visible.get(slot).copied()
                };
                if let Some(index) = index {
                    self.0.select(index);
                    let mut request =
                        appcore::viewkit::event::ContextMenuRequest::new(*position, vec![]);
                    let request_id = request.request_id;
                    let options = self.0.tab_options();
                    let actions = options
                        .iter()
                        .map(|(_, action, enabled)| enabled.then_some(action.clone()))
                        .collect();
                    *self.0.tab_context.borrow_mut() =
                        Some((request_id, self.0.browser.borrow().tab().id, actions));
                    request.items = options
                        .into_iter()
                        .enumerate()
                        .map(
                            |(i, (label, _, enabled))| appcore::viewkit::event::ContextMenuItem {
                                command_id: i as u32 + 1,
                                label: label.into(),
                                enabled,
                                checked: false,
                                destructive: false,
                                separator: false,
                            },
                        )
                        .collect();
                    c.show_context_menu(request);
                    c.request_redraw();
                    return EventResult::Consumed;
                }
            }
        }
        self.scroll(b.size.width, c.theme()).handle_event(b, e, c)
    }
}

struct Address(Rc<Core>);
impl View for Address {
    fn measure(&self, c: Constraints, m: &mut MeasureContext<'_>) -> Size {
        self.0.address.measure(c, m)
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        self.0.address_bounds.set(Some(b));
        if self.0.focus_address.get() {
            self.0.address_state.set_focused(true);
            self.0.address_ready.set(Some(b));
        }
        self.0.address.paint(b, c);
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        self.0.address.handle_event(b, e, c)
    }
}
impl View for BrowserView {
    fn measure(&self, c: Constraints, _: &mut MeasureContext<'_>) -> Size {
        c.constrain(c.maximum)
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        self.core.content_bounds.set(Some(b));
        self.core.drain();
        self.core.poll(c);
        if let Some(deadline) = self.core.save_at.get() {
            if std::time::Instant::now() >= deadline {
                self.core.persist();
            } else {
                c.request_redraw_at(deadline);
            }
        }
        self.content(c.theme, b.size.width).paint(b, c);
        if let Some(overlay) = self.core.engine.borrow().overlay() {
            overlay.paint(b, c);
        }
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        if let Some(overlay) = self.core.engine.borrow().overlay() {
            return overlay.handle_event(b, e, c);
        }
        if let ViewEvent::ContextMenuResult {
            request_id,
            command_id,
        } = e
        {
            let matches = self
                .core
                .tab_context
                .borrow()
                .as_ref()
                .is_some_and(|(id, _, _)| id == request_id);
            if matches {
                let (_, tab, actions) = self.core.tab_context.borrow_mut().take().unwrap();
                let index = self
                    .core
                    .browser
                    .borrow()
                    .tabs
                    .iter()
                    .position(|t| t.id == tab);
                if let Some(index) = index {
                    if let Some(action) = command_id
                        .and_then(|id| id.checked_sub(1))
                        .and_then(|id| actions.get(id as usize))
                        .and_then(Clone::clone)
                    {
                        self.core.select(index);
                        self.core.perform(action);
                    }
                }
                c.request_redraw();
                return EventResult::Consumed;
            }
        }
        let popup = self.suggestions(
            self.core.content_bounds.get().unwrap_or(b),
            &mut c.measure_context(),
        );
        let outside = matches!(e, ViewEvent::PointerFocusRequested { position }
            if !self.core.address_bounds.get().is_some_and(|r|r.contains(*position))
                && !popup.as_ref().is_some_and(|(bounds,_)|bounds.contains(*position)));
        if self.core.editing_address.get()
            && (outside || matches!(e, ViewEvent::FocusChanged { focused: false }))
        {
            if let Some(frame) = self.core.address_bounds.get() {
                self.core.address.handle_event(
                    frame,
                    &ViewEvent::KeyboardFocusRequested { bounds: None },
                    c,
                );
            }
            self.core.editing_address.set(false);
            self.core.address_bounds.set(None);
            c.request_redraw();
        }
        if matches!(
            e,
            ViewEvent::PointerFocusRequested { .. } | ViewEvent::FocusChanged { focused: false }
        ) {
            self.core.focus_address.set(false);
            self.core.address_ready.set(None);
        } else if !matches!(e, ViewEvent::KeyboardFocusRequested { .. }) {
            if let Some(target) = self.core.address_ready.take() {
                self.core.focus_address.set(false);
                self.core.address.handle_event(
                    target,
                    &ViewEvent::KeyboardFocusRequested {
                        bounds: Some(target),
                    },
                    c,
                );
                c.request_keyboard_focus(target);
            }
        }
        if !matches!(e, ViewEvent::KeyboardFocusRequested { .. }) {
            if matches!(
                e,
                ViewEvent::PointerFocusRequested { .. }
                    | ViewEvent::FocusChanged { focused: false }
            ) {
                self.core.find_focus.set(false);
                self.core.find_ready.set(None);
            } else if let Some(target) = self.core.find_ready.take() {
                self.core.find_focus.set(false);
                let content_bounds = self.core.content_bounds.get().unwrap_or(b);
                self.content(c.theme(), content_bounds.size.width)
                    .handle_event(
                        content_bounds,
                        &ViewEvent::KeyboardFocusRequested {
                            bounds: Some(target),
                        },
                        c,
                    );
                c.request_keyboard_focus(target);
            }
        }
        if matches!(
            e,
            ViewEvent::KeyPressed {
                key: Key::Escape,
                ..
            }
        ) && self.core.editing_address.get()
        {
            let url = self
                .core
                .browser
                .borrow()
                .tab()
                .document
                .as_ref()
                .map(|d| d.url.clone())
                .unwrap_or_default();
            self.core.address_state.set_value(url.clone());
            self.core.address_state.set_focused(false);
            let mut browser = self.core.browser.borrow_mut();
            let active = browser.active;
            browser.tabs[active].draft = url;
            drop(browser);
            self.core.editing_address.set(false);
            self.core.focus_address.set(false);
            self.core.address_ready.set(None);
            self.core.address_bounds.set(None);
            c.request_redraw();
            return EventResult::Consumed;
        }
        if let ViewEvent::KeyPressed { key, modifiers } = e {
            let action = if modifiers.alt() && !modifiers.shortcut() {
                match key {
                    Key::ArrowLeft => Some(Action::Back),
                    Key::ArrowRight => Some(Action::Forward),
                    _ => None,
                }
            } else if modifiers.shortcut() {
                match key {
                    Key::Character('t' | 'T') => Some(if modifiers.shift() {
                        Action::Reopen
                    } else {
                        Action::New
                    }),
                    Key::Character('q' | 'Q') => Some(Action::Quit),
                    Key::Character('w' | 'W') => {
                        Some(Action::Close(self.core.browser.borrow().tab().id))
                    }
                    Key::Character('r' | 'R') => Some(Action::Reload),
                    Key::Character('d' | 'D') => Some(Action::Bookmark),
                    Key::Character('h' | 'H') => Some(Action::History),
                    Key::Character('f' | 'F') => Some(Action::Find),
                    Key::Character('g' | 'G') => Some(Action::FindNext(modifiers.shift())),
                    Key::Character('+' | '=') => Some(Action::Zoom(10)),
                    Key::Character('-') => Some(Action::Zoom(-10)),
                    Key::Character('0') => Some(Action::Zoom(0)),
                    Key::Character('j' | 'J') => Some(Action::Downloads),
                    Key::Character(digit @ '1'..='9') => {
                        let visible = self.core.browser.borrow().visible_tabs();
                        let target = if *digit == '9' {
                            visible.last()
                        } else {
                            visible.get(*digit as usize - '1' as usize)
                        };
                        if let Some(&index) = target {
                            self.core.select(index);
                            c.request_redraw();
                        }
                        return EventResult::Consumed;
                    }
                    Key::Character('b' | 'B') => Some(Action::Bookmarks),
                    Key::Character('l' | 'L') => {
                        self.content(c.theme(), b.size.width).handle_event(
                            b,
                            &ViewEvent::KeyboardFocusRequested { bounds: None },
                            c,
                        );
                        self.core.focus_address();
                        c.request_redraw();
                        return EventResult::Consumed;
                    }
                    Key::Tab => {
                        let b = self.core.browser.borrow();
                        let visible = b.visible_tabs();
                        let len = visible.len();
                        let position = visible.iter().position(|i| *i == b.active).unwrap_or(0);
                        let index = visible[if modifiers.shift() {
                            (position + len - 1) % len
                        } else {
                            (position + 1) % len
                        }];
                        drop(b);
                        self.core.select(index);
                        c.request_redraw();
                        return EventResult::Consumed;
                    }
                    _ => None,
                }
            } else if *key == Key::Escape && self.core.finding.get() {
                Some(Action::CloseFind)
            } else if *key == Key::Escape && self.core.browser.borrow().tab().loading {
                Some(Action::Stop)
            } else {
                None
            };
            if let Some(action) = action {
                self.core.perform(action);
                c.request_redraw();
                return EventResult::Consumed;
            }
        }
        let overlay_result = popup
            .map(|(bounds, popup)| popup.handle_event(bounds, e, c))
            .unwrap_or(EventResult::Ignored);
        let result = if overlay_result.is_consumed() {
            overlay_result
        } else {
            self.content(c.theme(), b.size.width).handle_event(b, e, c)
        };
        if self.core.finish_input() {
            self.content(c.theme(), b.size.width).handle_event(
                b,
                &ViewEvent::KeyboardFocusRequested { bounds: None },
                c,
            );
            self.core.address_state.set_focused(true);
        }
        if result.is_consumed() {
            c.request_redraw();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Event, NavigationId};
    use appcore::viewkit::{
        draw_command::{DisplayList, DrawCommand},
        event::EventDispatcher,
        platform::{KeyModifiers, PlatformEvent},
        typography::TextMeasurer,
    };
    fn english_browser(engine: Box<dyn Engine>) -> BrowserView {
        BrowserView::with_language(engine, Language::English)
    }

    #[derive(Clone, Default)]
    struct Harness {
        commands: Rc<RefCell<Vec<Command>>>,
        events: Rc<RefCell<VecDeque<Event>>>,
        reject_tools: Rc<Cell<bool>>,
    }
    impl Engine for Harness {
        fn features(&self) -> crate::engine::Features {
            crate::engine::Features {
                find: true,
                zoom: true,
                downloads: true,
                reader: true,
                printing: true,
            }
        }
        fn available(&self) -> bool {
            true
        }
        fn send(&mut self, c: Command) -> Result<(), String> {
            if self.reject_tools.get() {
                return Err("Page tool unavailable".into());
            }
            self.commands.borrow_mut().push(c);
            Ok(())
        }
        fn poll(&mut self) -> Option<Event> {
            self.events.borrow_mut().pop_front()
        }
        fn page(&self, _: TabId) -> Option<Rc<dyn View>> {
            Some(Rc::new(Text::body("Engine page")))
        }
        fn next_poll_at(&self) -> Option<std::time::Instant> {
            None
        }
    }
    struct BrowserWindow<'a>(&'a BrowserView);
    fn window(view: &BrowserView) -> BrowserWindow<'_> {
        BrowserWindow(view)
    }
    impl BrowserWindow<'_> {
        fn frames(&self, b: Rect, theme: &Theme) -> (Rect, Rect) {
            let height = theme.layout.top_bar_height.max(40.0).min(b.size.height);
            let layout = appcore::window::DecorationLayout {
                height,
                controls_width: 112.0,
                state: appcore::window::WindowState::Normal,
            };
            (
                layout.custom_bounds(b),
                Rect::new(
                    b.origin.x,
                    b.origin.y + height,
                    b.size.width,
                    (b.size.height - height).max(0.0),
                ),
            )
        }
    }
    impl View for BrowserWindow<'_> {
        fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
            let (caption, body) = self.frames(b, c.theme);
            self.0.paint(body, c);
            drag_region(BrowserTitleBar(self.0.clone()))
                .including_controls()
                .paint(caption, c);
        }
        fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
            let (caption, body) = self.frames(b, c.theme());
            let mut result = EventResult::Ignored;
            if e.requires_broadcast() || e.position().is_none_or(|p| caption.contains(p)) {
                result = drag_region(BrowserTitleBar(self.0.clone()))
                    .including_controls()
                    .handle_event(caption, e, c);
            }
            if result.is_consumed() && !e.requires_broadcast() {
                return result;
            }
            if e.requires_broadcast() || e.position().is_none_or(|p| body.contains(p)) {
                result = result.merge(self.0.handle_event(body, e, c));
            }
            result
        }
    }
    fn snapshot(v: &BrowserView, b: Rect, theme: &Theme) -> (DisplayList, Vec<AccessibilityNode>) {
        let mut list = DisplayList::new();
        let mut nodes = vec![];
        let mut text = TextMeasurer::new();
        window(v).paint(
            b,
            &mut PaintContext::new(&mut list, theme, &theme.typography, &mut text)
                .with_accessibility_nodes(&mut nodes),
        );
        (list, nodes)
    }
    fn commit(
        v: &BrowserView,
        h: &Harness,
        url: &str,
        security: Security,
    ) -> (TabId, NavigationId) {
        v.core.perform(Action::Open(url.into()));
        let Command::Navigate {
            tab, navigation, ..
        } = h.commands.borrow().last().unwrap().clone()
        else {
            panic!("navigation request")
        };
        h.events.borrow_mut().extend([
            Event::Committed {
                tab,
                navigation,
                url: url.into(),
                title: "Engine title".into(),
                security,
                can_back: true,
                can_forward: false,
            },
            Event::Finished { tab, navigation },
        ]);
        snapshot(v, Rect::new(0., 0., 1000., 700.), &Theme::LIGHT);
        (tab, navigation)
    }
    #[test]
    fn integrated_caption_owns_tabs_and_new_tab_runs_once() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        let options = WindowOptions::new("Terra").titlebar(v.titlebar());
        assert_eq!(
            options.decoration(),
            appcore::window::DecorationMode::Integrated
        );
        assert!(options.validate().is_ok());
        let theme = Theme::LIGHT;
        let bounds = Rect::new(0.0, 0.0, 900.0, 600.0);
        let (_, nodes) = snapshot(&v, bounds, &theme);
        let height = theme.layout.top_bar_height.max(40.0);
        let tabs = nodes
            .iter()
            .find(|n| n.role == AccessibilityRole::TabList)
            .unwrap();
        assert!(tabs.bounds.origin.y + tabs.bounds.size.height <= height);
        let button = nodes
            .iter()
            .find(|n| n.label.as_deref() == Some("New Tab (Ctrl+T)"))
            .unwrap()
            .bounds;
        let point = Point::new(
            button.origin.x + button.size.width / 2.0,
            button.origin.y + button.size.height / 2.0,
        );
        let mut text = TextMeasurer::new();
        let mut context = EventContext::new(&theme, &theme.typography, &mut text);
        for event in [
            ViewEvent::PointerPressed {
                position: point,
                button: PointerButton::Primary,
            },
            ViewEvent::PointerReleased {
                position: point,
                button: PointerButton::Primary,
            },
        ] {
            window(&v).handle_event(bounds, &event, &mut context);
        }
        assert_eq!(v.core.browser.borrow().tabs.len(), 2);
        let mut list = DisplayList::new();
        let mut body_nodes = Vec::new();
        v.paint(
            Rect::new(0.0, height, 900.0, 600.0 - height),
            &mut PaintContext::new(&mut list, &theme, &theme.typography, &mut text)
                .with_accessibility_nodes(&mut body_nodes),
        );
        assert!(
            !body_nodes
                .iter()
                .any(|n| n.role == AccessibilityRole::TabList)
        );
        assert!(
            !body_nodes
                .iter()
                .any(|n| n.label.as_deref() == Some("More"))
        );
    }

    #[test]
    fn caption_tab_identities_survive_reordering_and_closing_a_neighbor() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        v.core.perform(Action::New);
        v.core.perform(Action::New);
        let capture = || {
            v.core.editing_address.set(false);
            let (_, nodes) = snapshot(&v, Rect::new(0.0, 0.0, 1100.0, 600.0), &Theme::LIGHT);
            let identities = nodes
                .iter()
                .filter(|n| n.role == AccessibilityRole::Tab)
                .map(|n| n.identity);
            let browser = v.core.browser.borrow();
            browser
                .visible_tabs()
                .into_iter()
                .map(|i| browser.tabs[i].id)
                .zip(identities)
                .collect::<BTreeMap<_, _>>()
        };
        let original = capture();
        v.core.perform(Action::Move(-1));
        assert_eq!(original, capture());
        let first = v.core.browser.borrow().tabs[0].id;
        v.core.perform(Action::Close(first));
        let remaining = capture();
        assert_eq!(remaining.len(), 2);
        assert!(
            remaining
                .iter()
                .all(|(id, identity)| original.get(id) == Some(identity))
        );
    }

    #[test]
    fn japanese_browser_chrome_keeps_actions_named_at_both_widths() {
        for (theme, width) in [(Theme::MATERIAL_LIGHT, 520.0), (Theme::MATERIAL_DARK, 980.0)] {
            let v = BrowserView::with_language(Box::new(crate::engine::Unavailable), Language::Japanese);
            let bounds = Rect::new(0.0, 0.0, width, 610.0);
            let (list, nodes) = snapshot(&v, bounds, &theme);
            let painted = |list: &DisplayList, label: &str| list.commands().iter().any(
                |draw| matches!(draw, DrawCommand::DrawText { command } if command.text == label)
            );
            assert!(!painted(&list, "スタートページ"));
            for name in ["ブラウザーのタブ", "「新しいタブ」を閉じる", "新しいタブ (Ctrl+T)", "その他の操作"] {
                assert!(nodes.iter().any(|node| node.label.as_deref() == Some(name)), "missing {name}");
            }
            v.core.perform(Action::EditAddress);
            let (_, nodes) = snapshot(&v, bounds, &theme);
            assert!(nodes.iter().any(|node| node.label.as_deref() == Some("Webサイトのアドレスを入力")));
            v.core.perform(Action::Downloads);
            let (list, _) = snapshot(&v, bounds, &theme);
            assert!(painted(&list, "ダウンロードはありません。"));
            v.core.perform(Action::Settings);
            let (list, _) = snapshot(&v, bounds, &theme);
            assert!(painted(&list, "検索エンジン"));
            assert!(painted(&list, "アドレスのみ"));
        }
    }

    #[test]
    fn disconnected_engine_is_honest_and_navigation_controls_are_disabled() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        v.core.perform(Action::Open("example.org".into()));
        let (list, nodes) = snapshot(&v, Rect::new(0., 0., 800., 600.), &Theme::LIGHT);
        assert!(v.core.browser.borrow().tab().error.is_some());
        assert!(v.core.browser.borrow().history.is_empty());
        for label in ["Back", "Forward", "Reload"] {
            assert!(
                !nodes
                    .iter()
                    .find(|n| n.label.as_deref() == Some(label))
                    .unwrap()
                    .enabled
            );
        }
        assert!(list.commands().iter().any(
            |c| matches!(c,DrawCommand::DrawText{command} if command.text=="Unable to Open Page")
        ));
        assert!(!list.commands().iter().any(
            |c| matches!(c,DrawCommand::DrawText{command} if command.text=="Secure connection")
        ));
    }
    #[test]
    fn backend_commits_drive_page_security_history_and_bookmarks() {
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        commit(&v, &h, "https://example.org/", Security::Unknown);
        assert_eq!(v.core.browser.borrow().history.len(), 1);
        assert_eq!(v.core.browser.borrow().tab().security, Security::Unknown);
        v.core.perform(Action::Bookmark);
        assert_eq!(v.core.browser.borrow().bookmarks.len(), 1);
        let (list, nodes) = snapshot(&v, Rect::new(0., 0., 800., 600.), &Theme::LIGHT);
        assert!(
            nodes
                .iter()
                .find(|n| n.label.as_deref() == Some("Back"))
                .unwrap()
                .enabled
        );
        assert!(
            list.commands()
                .iter()
                .any(|c| matches!(c,DrawCommand::DrawText{command} if command.text=="Engine page"))
        );
        assert!(list.commands().iter().any(|c|matches!(c,DrawCommand::DrawText{command} if command.text=="HTTPS · Certificate details unavailable")));
        v.core.perform(Action::ClearHistory);
        assert!(v.core.browser.borrow().history.is_empty());
        assert_eq!(v.core.browser.borrow().bookmarks.len(), 1);
        v.core.perform(Action::Back);
        assert!(matches!(
            h.commands.borrow().last(),
            Some(Command::Back { .. })
        ));
        commit(&v, &h, "http://example.org/", Security::Insecure);
        let (list, _) = snapshot(&v, Rect::new(0., 0., 800., 600.), &Theme::LIGHT);
        assert!(list.commands().iter().any(|c| matches!(c,DrawCommand::DrawText{command} if command.text=="Connection is not secure")));
    }
    #[test]
    fn closing_tabs_tracks_the_active_address_editor() {
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        let (page, _) = commit(&v, &h, "https://example.org/", Security::Secure);
        v.core.perform(Action::New);
        let blank = v.core.browser.borrow().tab().id;
        assert!(v.core.editing_address.get());
        v.core.perform(Action::Close(blank));
        assert!(!v.core.editing_address.get());
        assert!(!v.core.focus_address.get());
        assert_eq!(v.core.address_state.value(), "https://example.org/");
        v.core.perform(Action::New);
        v.core.address_state.set_value("unsent");
        v.core.perform(Action::Close(page));
        assert!(v.core.editing_address.get());
        assert_eq!(v.core.address_state.value(), "unsent");
        let last = v.core.browser.borrow().tab().id;
        v.core.perform(Action::Close(last));
        assert!(v.core.editing_address.get());
        assert_eq!(v.core.address_state.value(), "");
    }
    #[test]
    fn per_tab_drafts_and_closed_sessions_do_not_leak_into_other_tabs() {
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        commit(&v, &h, "https://example.org/", Security::Secure);
        let first = v.core.browser.borrow().tab().id;
        v.core.perform(Action::New);
        v.core.browser.borrow_mut().tabs[1].draft = "unsent.example".into();
        v.core.sync_address();
        v.core.select(0);
        assert_eq!(v.core.address_state.value(), "https://example.org/");
        v.core.select(1);
        assert_eq!(v.core.address_state.value(), "unsent.example");
        v.core.perform(Action::Close(first));
        assert_eq!(v.core.browser.borrow().tabs.len(), 1);
        assert_eq!(v.core.address_state.value(), "unsent.example");
        assert!(h.commands.borrow().contains(&Command::Close(first)));
    }
    #[test]
    fn asynchronous_commits_do_not_overwrite_an_address_being_edited() {
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        v.core.perform(Action::Open("https://example.org/".into()));
        let Command::Navigate {
            tab, navigation, ..
        } = h.commands.borrow().last().unwrap().clone()
        else {
            panic!()
        };
        v.core.address_state.set_focused(true);
        v.core.address_state.set_value("editing.example");
        h.events.borrow_mut().push_back(Event::Committed {
            tab,
            navigation,
            url: "https://example.org/redirect".into(),
            title: "Redirect".into(),
            security: Security::Secure,
            can_back: false,
            can_forward: false,
        });
        snapshot(&v, Rect::new(0., 0., 800., 600.), &Theme::LIGHT);
        assert_eq!(v.core.address_state.value(), "editing.example");
        assert_eq!(v.core.browser.borrow().tab().draft, "editing.example");
        assert_eq!(
            v.core.browser.borrow().tab().document.as_ref().unwrap().url,
            "https://example.org/redirect"
        );
    }
    #[test]
    fn native_chrome_keeps_address_and_actions_separate_and_small_panels_can_close() {
        for theme in [Theme::LIGHT, Theme::DARK] {
            let v = english_browser(Box::new(crate::engine::Unavailable));
            for width in [320., 640., 1100.] {
                let b = Rect::new(0., 0., width, 480.);
                v.core.focus_address();
                let (_, nodes) = snapshot(&v, b, &theme);
                let field = nodes
                    .iter()
                    .find(|n| n.role == AccessibilityRole::TextField)
                    .unwrap()
                    .bounds;
                assert!(field.size.width > 0. && field.size.height > 0.);
                assert!(field.origin.x >= 0. && field.origin.x + field.size.width <= width + 0.1);
                for label in ["Back", "Forward", "Reload", "Bookmark Page", "More"] {
                    let Some(node) = nodes.iter().find(|n| n.label.as_deref() == Some(label))
                    else {
                        assert!(
                            width == 320.
                                && matches!(label, "Forward" | "Reload" | "Bookmark Page")
                        );
                        continue;
                    };
                    assert!(
                        node.bounds.intersection(field).is_none(),
                        "{label} overlaps address at {width}"
                    );
                }
                v.core.perform(Action::History);
                let (_, nodes) = snapshot(&v, b, &theme);
                assert!(
                    nodes
                        .iter()
                        .any(|n| n.label.as_deref() == Some("Close Sidebar"))
                );
                v.core.perform(Action::ClosePanel);
            }
        }
    }
    #[test]
    fn more_menu_survives_repaint_and_newly_selected_tabs_are_revealed() {
        use appcore::viewkit::platform::PointerButton;
        let v = english_browser(Box::new(crate::engine::Unavailable));
        let b = Rect::new(0., 0., 320., 480.);
        let theme = Theme::LIGHT;
        let (_, nodes) = snapshot(&v, b, &theme);
        let more = nodes
            .iter()
            .find(|n| n.label.as_deref() == Some("More"))
            .unwrap()
            .bounds;
        let p = Point::new(
            more.origin.x + more.size.width / 2.,
            more.origin.y + more.size.height / 2.,
        );
        let mut text = TextMeasurer::new();
        let mut c = EventContext::new(&theme, &theme.typography, &mut text);
        window(&v).handle_event(
            b,
            &ViewEvent::PointerPressed {
                position: p,
                button: PointerButton::Primary,
            },
            &mut c,
        );
        window(&v).handle_event(
            b,
            &ViewEvent::PointerReleased {
                position: p,
                button: PointerButton::Primary,
            },
            &mut c,
        );
        let request = c.take_context_menu_request().expect("symbol command menu");
        assert!(request.items.iter().any(|item| item.label == "Forward"));
        assert!(request.items.iter().any(|item| item.label == "Reload"));
        assert!(
            !request
                .items
                .iter()
                .find(|i| i.label == "Reopen Closed Tab")
                .unwrap()
                .enabled
        );
        snapshot(&v, b, &theme);
        window(&v).handle_event(
            b,
            &ViewEvent::ContextMenuResult {
                request_id: request.request_id,
                command_id: Some(1),
            },
            &mut c,
        );
        assert_eq!(v.core.browser.borrow().tabs.len(), 2);
        for _ in 0..8 {
            v.core.perform(Action::New);
        }
        window(&v).handle_event(
            b,
            &ViewEvent::KeyPressed {
                key: Key::Escape,
                modifiers: KeyModifiers::default(),
            },
            &mut c,
        );
        snapshot(&v, b, &theme);
        assert!(v.core.tab_scroll.offset_x() > 0.);
        let old = v.core.tab_scroll.offset_x();
        snapshot(&v, b, &theme);
        assert_eq!(v.core.tab_scroll.offset_x(), old);
    }

    #[test]
    fn selected_segment_click_expands_the_address_and_escape_restores_the_title() {
        use appcore::viewkit::platform::{ButtonState, PointerButton};
        let v = english_browser(Box::new(crate::engine::Unavailable));
        let b = Rect::new(0., 0., 800., 480.);
        let theme = Theme::LIGHT;
        let (_, nodes) = snapshot(&v, b, &theme);
        assert!(!nodes.iter().any(|n| n.role == AccessibilityRole::TextField));
        let tab = nodes
            .iter()
            .find(|n| n.role == AccessibilityRole::Tab && n.selected)
            .unwrap()
            .bounds;
        let mut d = EventDispatcher::new();
        d.set_accessibility_nodes(&nodes);
        let mut text = TextMeasurer::new();
        let mut c = EventContext::new(&theme, &theme.typography, &mut text);
        d.dispatch(&window(&v), b, &PlatformEvent::Focused(true), &mut c);
        d.dispatch(
            &window(&v),
            b,
            &PlatformEvent::PointerMoved {
                x: tab.origin.x + tab.size.width * 0.4,
                y: tab.origin.y + tab.size.height / 2.,
            },
            &mut c,
        );
        for state in [ButtonState::Pressed, ButtonState::Released] {
            d.dispatch(
                &window(&v),
                b,
                &PlatformEvent::PointerButton {
                    button: PointerButton::Primary,
                    state,
                },
                &mut c,
            );
        }
        assert!(v.core.editing_address.get());
        let (_, nodes) = snapshot(&v, b, &theme);
        d.set_accessibility_nodes(&nodes);
        assert_eq!(
            nodes
                .iter()
                .filter(|n| n.role == AccessibilityRole::TextField)
                .count(),
            1
        );
        d.dispatch(
            &window(&v),
            b,
            &PlatformEvent::TextInput {
                text: "example.org".into(),
            },
            &mut c,
        );
        assert_eq!(v.core.address_state.value(), "example.org");
        d.dispatch(
            &window(&v),
            b,
            &PlatformEvent::KeyPressed {
                key: Key::Escape,
                modifiers: KeyModifiers::default(),
            },
            &mut c,
        );
        assert!(!v.core.editing_address.get());
        assert!(
            !snapshot(&v, b, &theme)
                .1
                .iter()
                .any(|n| n.role == AccessibilityRole::TextField)
        );
        assert!(v.core.browser.borrow().history.is_empty());
    }
    #[test]
    fn right_hand_actions_open_a_right_hand_sidebar() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        let b = Rect::new(0., 0., 1100., 700.);
        for action in [Action::History, Action::Bookmarks] {
            v.core.perform(action);
            let (_, nodes) = snapshot(&v, b, &Theme::LIGHT);
            let close = nodes
                .iter()
                .find(|n| n.label.as_deref() == Some("Close Sidebar"))
                .unwrap()
                .bounds;
            assert!(close.origin.x > b.size.width * 0.5);
            v.core.perform(Action::ClosePanel);
        }
    }

    #[test]
    fn navigation_icons_keep_equal_targets_and_horizontal_spacing() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        for theme in [Theme::LIGHT, Theme::DARK] {
            for width in [320., 800., 1100.] {
                for editing in [false, true] {
                    v.core.editing_address.set(editing);
                    let (_, nodes) = snapshot(&v, Rect::new(0., 0., width, 480.), &theme);
                    let buttons: Vec<_> = [
                        "Back",
                        "Forward",
                        "Reload",
                        "New Tab (Ctrl+T)",
                        "Bookmark Page",
                        "Downloads",
                        "More",
                    ]
                    .into_iter()
                    .filter_map(|label| {
                        nodes
                            .iter()
                            .find(|n| {
                                n.role == AccessibilityRole::Button
                                    && n.label.as_deref() == Some(label)
                            })
                            .map(|n| n.bounds)
                    })
                    .collect();
                    for button in &buttons {
                        assert!(
                            (button.size.width - theme.layout.compact_control_height).abs() < 0.1
                        );
                        assert!((button.size.height - buttons[0].size.height).abs() < 0.1);
                        assert!((button.origin.y - buttons[0].origin.y).abs() < 0.1);
                    }
                    let tabs = nodes
                        .iter()
                        .find(|n| n.role == AccessibilityRole::Tab)
                        .unwrap()
                        .bounds;
                    for pair in buttons.windows(2) {
                        if pair[0].origin.x < tabs.origin.x && pair[1].origin.x > tabs.origin.x {
                            continue;
                        }
                        let gap = pair[1].origin.x - pair[0].origin.x - pair[0].size.width;
                        assert!((gap - theme.spacing.small).abs() < 0.1, "gap={gap}");
                    }
                    let left = buttons[0].origin.x;
                    let last = buttons.last().unwrap();
                    let custom_right = width - 112.0;
                    let right = custom_right - last.origin.x - last.size.width;
                    assert!((left - right).abs() < 0.1);
                    assert!(left >= theme.spacing.small);
                    assert!(tabs.size.width > 0.0);
                    for button in &buttons {
                        assert!(button.origin.x + button.size.width <= custom_right + 0.1);
                        assert!(button.intersection(tabs).is_none());
                    }
                }
            }
        }
    }

    #[test]
    fn selected_tab_is_the_only_address_control_and_more_is_symbol_only() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        v.core.perform(Action::New);
        v.core.perform(Action::New);
        for theme in [Theme::LIGHT, Theme::DARK] {
            for width in [320., 800., 1100.] {
                v.core.focus_address();
                let (list, nodes) = snapshot(&v, Rect::new(0., 0., width, 480.), &theme);
                let fields: Vec<_> = nodes
                    .iter()
                    .filter(|n| n.role == AccessibilityRole::TextField)
                    .collect();
                assert_eq!(fields.len(), 1);
                let tab = nodes
                    .iter()
                    .find(|n| n.role == AccessibilityRole::Tab && n.selected)
                    .unwrap()
                    .bounds;
                let field = fields[0].bounds;
                assert!(
                    field.origin.x >= tab.origin.x
                        && field.origin.x + field.size.width <= tab.origin.x + tab.size.width + 0.1
                );
                assert!(
                    field.origin.y >= tab.origin.y
                        && field.origin.y + field.size.height
                            <= tab.origin.y + tab.size.height + 0.1
                );
                assert!(
                    nodes.iter().any(|n| n.role == AccessibilityRole::Button
                        && n.label.as_deref() == Some("More"))
                );
                assert!(!list.commands().iter().any(|c|matches!(c,DrawCommand::DrawText{command} if matches!(command.text.as_str(),"File"|"Edit"|"View"|"More"))));
            }
        }
    }

    #[test]
    fn numbered_shortcuts_ignore_missing_tabs_in_the_active_group() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        v.core.perform(Action::NewGroup);
        v.core.bookmark_title.set_value("Research");
        v.core.perform(Action::CreateGroup);
        v.core.perform(Action::New);
        v.core.select(1);
        v.core.focus_address();
        v.core.address_state.set_value("unsent.example");
        let b = Rect::new(0., 0., 800., 600.);
        let theme = Theme::LIGHT;
        let mut d = EventDispatcher::new();
        let mut text = TextMeasurer::new();
        let mut c = EventContext::new(&theme, &theme.typography, &mut text);
        d.set_accessibility_nodes(&snapshot(&v, b, &theme).1);
        d.dispatch(&window(&v), b, &PlatformEvent::Focused(true), &mut c);
        let mut press = |digit| {
            d.dispatch(
                &window(&v),
                b,
                &PlatformEvent::KeyPressed {
                    key: Key::Character(digit),
                    modifiers: KeyModifiers::from_bits(KeyModifiers::CONTROL),
                },
                &mut c,
            );
            v.core.browser.borrow().active
        };
        assert_eq!(press('3'), 1);
        assert_eq!(press('8'), 1);
        assert_eq!(v.core.address_state.value(), "unsent.example");
        assert!(v.core.address_state.is_focused());
        assert_eq!(press('2'), 2);
        assert_eq!(press('1'), 1);
        assert_eq!(press('9'), 2);
    }

    #[test]
    fn ctrl_l_enter_and_tab_shortcuts_work_through_the_real_dispatcher() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        let b = Rect::new(0., 0., 800., 600.);
        let theme = Theme::LIGHT;
        let mut d = EventDispatcher::new();
        let mut text = TextMeasurer::new();
        let mut c = EventContext::new(&theme, &theme.typography, &mut text);
        d.set_accessibility_nodes(&snapshot(&v, b, &theme).1);
        d.dispatch(&window(&v), b, &PlatformEvent::Focused(true), &mut c);
        let ctrl = KeyModifiers::from_bits(KeyModifiers::CONTROL);
        d.dispatch(
            &window(&v),
            b,
            &PlatformEvent::KeyPressed {
                key: Key::Character('l'),
                modifiers: ctrl,
            },
            &mut c,
        );
        d.set_accessibility_nodes(&snapshot(&v, b, &theme).1);
        d.dispatch(
            &window(&v),
            b,
            &PlatformEvent::TextInput {
                text: "example.org".into(),
            },
            &mut c,
        );
        assert_eq!(v.core.address_state.value(), "example.org");
        assert!(
            v.core.address_state.is_focused(),
            "address focus must survive dispatcher reconciliation"
        );
        d.dispatch(
            &window(&v),
            b,
            &PlatformEvent::KeyPressed {
                key: Key::Enter,
                modifiers: KeyModifiers::default(),
            },
            &mut c,
        );
        assert!(v.core.browser.borrow().tab().error.is_some());
        assert!(v.core.browser.borrow().history.is_empty());
        d.dispatch(
            &window(&v),
            b,
            &PlatformEvent::KeyPressed {
                key: Key::Character('t'),
                modifiers: ctrl,
            },
            &mut c,
        );
        assert_eq!(v.core.browser.borrow().tabs.len(), 2);
        d.dispatch(
            &window(&v),
            b,
            &PlatformEvent::KeyPressed {
                key: Key::Character('w'),
                modifiers: ctrl,
            },
            &mut c,
        );
        assert_eq!(v.core.browser.borrow().tabs.len(), 1);
    }
    #[test]
    fn bookmark_editor_and_tab_groups_work_without_a_renderer() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        v.core.perform(Action::AddBookmark);
        v.core.bookmark_title.set_value("mochiOS");
        v.core.bookmark_url.set_value("mochios.org");
        v.core.perform(Action::SaveBookmark);
        assert_eq!(
            v.core.browser.borrow().bookmarks[0].url,
            "https://mochios.org/"
        );
        assert_eq!(v.core.panel.get(), Panel::Bookmarks);
        v.core
            .perform(Action::EditBookmark("https://mochios.org/".into()));
        v.core.bookmark_title.set_value("Documentation");
        v.core.bookmark_url.set_value("docs.mochios.org");
        v.core.perform(Action::SaveBookmark);
        assert_eq!(v.core.browser.borrow().bookmarks.len(), 1);
        assert_eq!(v.core.browser.borrow().bookmarks[0].title, "Documentation");
        assert!(v.core.browser.borrow().history.is_empty());
        v.core.perform(Action::NewGroup);
        v.core.bookmark_title.set_value("Research");
        v.core.perform(Action::CreateGroup);
        assert_eq!(v.core.browser.borrow().tab().group, "Research");
        v.core.perform(Action::New);
        v.core.perform(Action::Pin);
        let b = Rect::new(0., 0., 900., 600.);
        let (_, nodes) = snapshot(&v, b, &Theme::LIGHT);
        let visible = v.core.browser.borrow().visible_tabs().len();
        assert_eq!(visible, 2);
        assert_eq!(
            nodes
                .iter()
                .filter(|n| n.role == AccessibilityRole::Tab)
                .count(),
            1
        ); // active inline URL editor
        v.core.editing_address.set(false);
        let (_, nodes) = snapshot(&v, b, &Theme::LIGHT);
        assert_eq!(
            nodes
                .iter()
                .filter(|n| n.role == AccessibilityRole::Tab)
                .count(),
            2
        );
        v.core.perform(Action::SelectGroup("Default".into()));
        assert_eq!(v.core.browser.borrow().visible_tabs().len(), 1);
    }
    #[test]
    fn page_tools_use_document_ids_and_errors_do_not_destroy_the_page() {
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        let (tab, document) = commit(&v, &h, "example.org", Security::Secure);
        v.core.perform(Action::Zoom(10));
        assert_eq!(v.core.browser.borrow().tab().zoom, 110);
        assert_eq!(
            h.commands.borrow().last(),
            Some(&Command::SetZoom {
                tab,
                document,
                percent: 110
            })
        );
        v.core.perform(Action::Reader);
        assert_eq!(
            h.commands.borrow().last(),
            Some(&Command::ToggleReader { tab, document })
        );
        v.core.perform(Action::Print);
        assert_eq!(
            h.commands.borrow().last(),
            Some(&Command::Print { tab, document })
        );
        v.core.perform(Action::Find);
        v.core.find_text.set_value("mochi");
        v.core.perform(Action::FindNext(false));
        let request = match h.commands.borrow().last().unwrap() {
            Command::Find { request, .. } => *request,
            _ => panic!(),
        };
        h.events.borrow_mut().push_back(Event::FindResult {
            tab,
            document,
            request,
            current: 1,
            total: 4,
        });
        snapshot(&v, Rect::new(0., 0., 900., 600.), &Theme::LIGHT);
        assert_eq!(v.core.browser.borrow().tab().find, Some((request, 1, 4)));
        v.core.perform(Action::CloseFind);
        assert!(!v.core.finding.get());
        assert_eq!(
            h.commands.borrow().last(),
            Some(&Command::ClearFind { tab, document })
        );
        h.reject_tools.set(true);
        v.core.perform(Action::Zoom(10));
        assert_eq!(v.core.browser.borrow().tab().zoom, 110);
        assert!(v.core.browser.borrow().tab().document.is_some());
        assert!(v.core.browser.borrow().tab().error.is_none());
        assert!(
            v.core
                .feedback
                .borrow()
                .as_ref()
                .unwrap()
                .contains("unavailable")
        );
    }
    #[test]
    fn find_keyboard_focus_and_submit_reach_the_engine() {
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        commit(&v, &h, "example.org", Security::Secure);
        let bounds = Rect::new(0., 0., 900., 600.);
        let theme = Theme::LIGHT;
        let mut d = EventDispatcher::new();
        let mut text = TextMeasurer::new();
        let mut c = EventContext::new(&theme, &theme.typography, &mut text);
        d.set_accessibility_nodes(&snapshot(&v, bounds, &theme).1);
        d.dispatch(&window(&v), bounds, &PlatformEvent::Focused(true), &mut c);
        d.dispatch(
            &window(&v),
            bounds,
            &PlatformEvent::KeyPressed {
                key: Key::Character('f'),
                modifiers: KeyModifiers::from_bits(KeyModifiers::CONTROL),
            },
            &mut c,
        );
        d.set_accessibility_nodes(&snapshot(&v, bounds, &theme).1);
        d.dispatch(
            &window(&v),
            bounds,
            &PlatformEvent::TextInput {
                text: "hello".into(),
            },
            &mut c,
        );
        assert_eq!(v.core.find_text.value(), "hello");
        d.dispatch(
            &window(&v),
            bounds,
            &PlatformEvent::KeyPressed {
                key: Key::Enter,
                modifiers: KeyModifiers::default(),
            },
            &mut c,
        );
        assert!(
            h.commands
                .borrow()
                .iter()
                .any(|command| matches!(command,Command::Find{text,..} if text=="hello"))
        );
        d.dispatch(
            &window(&v),
            bounds,
            &PlatformEvent::KeyPressed {
                key: Key::Escape,
                modifiers: KeyModifiers::default(),
            },
            &mut c,
        );
        assert!(!v.core.finding.get());
    }
    #[test]
    fn download_progress_requires_explicit_acceptance_and_real_completion() {
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        let (tab, document) = commit(&v, &h, "example.org", Security::Secure);
        h.events.borrow_mut().push_back(Event::DownloadOffered {
            id: 5,
            tab,
            document,
            url: "https://example.org/file".into(),
            name: "report.pdf".into(),
            total: Some(100),
        });
        snapshot(&v, Rect::new(0., 0., 900., 600.), &Theme::LIGHT);
        assert_eq!(
            v.core.browser.borrow().downloads[0].state,
            DownloadState::Offered
        );
        assert!(!h.commands.borrow().contains(&Command::AcceptDownload(5)));
        v.core.perform(Action::AcceptDownload(5));
        assert_eq!(
            h.commands.borrow().last(),
            Some(&Command::AcceptDownload(5))
        );
        h.events.borrow_mut().extend([
            Event::DownloadProgress {
                id: 5,
                received: 25,
            },
            Event::DownloadFailed {
                id: 5,
                message: "Disk full".into(),
            },
            Event::DownloadFinished { id: 5 },
        ]);
        snapshot(&v, Rect::new(0., 0., 900., 600.), &Theme::LIGHT);
        assert_eq!(
            v.core.browser.borrow().downloads[0].state,
            DownloadState::Failed("Disk full".into())
        );
        v.core.perform(Action::ClearDownloads);
        assert!(v.core.browser.borrow().downloads.is_empty());
    }
    #[test]
    fn link_requests_preserve_foreground_and_block_unsolicited_or_stale_popups() {
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        let (source, document) = commit(&v, &h, "example.org", Security::Secure);
        let request = |generation, user_initiated| Event::OpenTabRequested {
            source,
            document: generation,
            url: "https://second.example/".into(),
            background: true,
            user_initiated,
        };
        h.events
            .borrow_mut()
            .extend([request(document, false), request(document + 1, true)]);
        snapshot(&v, Rect::new(0., 0., 900., 600.), &Theme::LIGHT);
        assert_eq!(v.core.browser.borrow().tabs.len(), 1);
        h.events.borrow_mut().push_back(request(document, true));
        snapshot(&v, Rect::new(0., 0., 900., 600.), &Theme::LIGHT);
        let b = v.core.browser.borrow();
        assert_eq!(b.tabs.len(), 2);
        assert_eq!(b.tab().id, source);
        assert_eq!(b.history.len(), 1);
        assert!(b.tabs[1].document.is_none());
        assert!(h.commands.borrow().iter().any(|command|matches!(command,Command::Navigate{tab,url,..} if *tab!=source && url=="https://second.example/")));
    }
    #[test]
    fn new_panels_use_native_controls_and_keep_close_reachable_at_small_sizes() {
        for theme in [Theme::LIGHT, Theme::DARK] {
            for width in [320., 640., 1100.] {
                let v = english_browser(Box::new(crate::engine::Unavailable));
                for action in [
                    Action::Tabs,
                    Action::ReadingList,
                    Action::Downloads,
                    Action::Settings,
                    Action::AddBookmark,
                    Action::NewGroup,
                ] {
                    v.core.perform(Action::ClosePanel);
                    v.core.perform(action);
                    let (_, nodes) = snapshot(&v, Rect::new(0., 0., width, 480.), &theme);
                    let close = nodes
                        .iter()
                        .find(|n| n.label.as_deref() == Some("Close Sidebar"))
                        .unwrap();
                    assert!(
                        close.bounds.origin.x >= 0.
                            && close.bounds.origin.x + close.bounds.size.width <= width + 0.1
                    );
                }
            }
        }
    }
    #[test]
    fn local_address_suggestions_survive_pointer_focus_and_open_the_chosen_url() {
        use appcore::viewkit::platform::ButtonState;
        let h = Harness::default();
        let v = english_browser(Box::new(h.clone()));
        v.core
            .browser
            .borrow_mut()
            .add_bookmark("Saved Docs", "docs.example.org")
            .unwrap();
        v.core.focus_address();
        v.core.address_state.set_value("docs");
        let bounds = Rect::new(0., 0., 900., 600.);
        let theme = Theme::LIGHT;
        let (_, nodes) = snapshot(&v, bounds, &theme);
        let row = nodes
            .iter()
            .rev()
            .find(|n| n.label.as_deref() == Some("Saved Docs"))
            .expect("local suggestion")
            .bounds;
        let mut dispatcher = EventDispatcher::new();
        let mut text = TextMeasurer::new();
        let mut context = EventContext::new(&theme, &theme.typography, &mut text);
        dispatcher.set_accessibility_nodes(&nodes);
        dispatcher.dispatch(
            &window(&v),
            bounds,
            &PlatformEvent::Focused(true),
            &mut context,
        );
        dispatcher.dispatch(
            &window(&v),
            bounds,
            &PlatformEvent::PointerMoved {
                x: row.origin.x + 12.,
                y: row.origin.y + row.size.height * 0.5,
            },
            &mut context,
        );
        for state in [ButtonState::Pressed, ButtonState::Released] {
            dispatcher.dispatch(
                &window(&v),
                bounds,
                &PlatformEvent::PointerButton {
                    button: PointerButton::Primary,
                    state,
                },
                &mut context,
            );
        }
        assert!(
            h.commands
                .borrow()
                .iter()
                .any(|c| matches!(c,Command::Navigate{url,..} if url=="https://docs.example.org/"))
        );
        assert!(!v.core.editing_address.get());
        assert!(v.core.browser.borrow().history.is_empty());
    }
    #[test]
    fn tab_context_menu_uses_shared_request_ids_and_keeps_its_original_target() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        v.core.browser.borrow_mut().tabs[0].draft = "https://first.example/".into();
        v.core.perform(Action::New);
        v.core.browser.borrow_mut().tabs[1].draft = "https://second.example/".into();
        v.core.editing_address.set(false);
        let bounds = Rect::new(0., 0., 900., 600.);
        let theme = Theme::LIGHT;
        let (_, nodes) = snapshot(&v, bounds, &theme);
        let first = nodes
            .iter()
            .find(|n| n.role == AccessibilityRole::Tab)
            .unwrap()
            .bounds;
        let more = nodes
            .iter()
            .find(|n| n.label.as_deref() == Some("More"))
            .unwrap()
            .bounds;
        let mut text = TextMeasurer::new();
        let mut context = EventContext::new(&theme, &theme.typography, &mut text);
        let more_point = Point::new(
            more.origin.x + more.size.width * 0.5,
            more.origin.y + more.size.height * 0.5,
        );
        window(&v).handle_event(
            bounds,
            &ViewEvent::PointerPressed {
                position: more_point,
                button: PointerButton::Primary,
            },
            &mut context,
        );
        window(&v).handle_event(
            bounds,
            &ViewEvent::PointerReleased {
                position: more_point,
                button: PointerButton::Primary,
            },
            &mut context,
        );
        let menu = context.take_context_menu_request().unwrap();
        let point = Point::new(
            first.origin.x + 8.,
            first.origin.y + first.size.height * 0.5,
        );
        window(&v).handle_event(
            bounds,
            &ViewEvent::PointerPressed {
                position: point,
                button: PointerButton::Secondary,
            },
            &mut context,
        );
        let tab_menu = context.take_context_menu_request().unwrap();
        assert_ne!(menu.request_id, tab_menu.request_id);
        v.core.select(1);
        window(&v).handle_event(
            bounds,
            &ViewEvent::ContextMenuResult {
                request_id: tab_menu.request_id,
                command_id: Some(1),
            },
            &mut context,
        );
        assert_eq!(v.core.browser.borrow().tabs.len(), 3);
        assert_eq!(
            v.core.browser.borrow().tab().draft,
            "https://first.example/"
        );
        window(&v).handle_event(
            bounds,
            &ViewEvent::ContextMenuResult {
                request_id: tab_menu.request_id,
                command_id: Some(1),
            },
            &mut context,
        );
        assert_eq!(v.core.browser.borrow().tabs.len(), 3);
    }
    #[test]
    fn new_tab_focuses_the_address_without_a_start_page() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        v.core.perform(Action::New);
        assert!(v.core.editing_address.get());
        assert!(v.core.address_state.value().is_empty());
        let (list, _) = snapshot(&v, Rect::new(0., 0., 900., 600.), &Theme::LIGHT);
        for command in list.commands() {
            if let DrawCommand::DrawText { command } = command {
                assert!(!(command.text == "Start Page" || command.text == "Keep your favourite websites here."));
            }
        }
    }

    #[test]
    fn storage_errors_remain_visible_after_unrelated_browser_actions() {
        let v = english_browser(Box::new(crate::engine::Unavailable));
        *v.core.storage_error.borrow_mut() =
            Some("Changes not saved: browser data is in use.".into());
        v.core.perform(Action::Settings);
        let (list, _) = snapshot(&v, Rect::new(0., 0., 900., 600.), &Theme::LIGHT);
        assert!(list.commands().iter().any(|c|matches!(c,DrawCommand::DrawText{command} if command.text.starts_with("Changes not saved:"))));
        v.core.perform(Action::New);
        let (list, _) = snapshot(&v, Rect::new(0., 0., 900., 600.), &Theme::LIGHT);
        assert!(list.commands().iter().any(|c|matches!(c,DrawCommand::DrawText{command} if command.text.starts_with("Changes not saved:"))));
    }
}

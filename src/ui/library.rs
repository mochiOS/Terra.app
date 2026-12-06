//! Native browser libraries and page tools. All page operations cross Engine.
use super::*;
impl Core {
    fn group_label<'a>(&self, group: &'a str) -> &'a str {
        if group == crate::browser::DEFAULT_GROUP {
            self.language.text(group, "デフォルト")
        } else {
            group
        }
    }

    pub(super) fn tab_options(&self) -> Vec<(&'static str, Action, bool)> {
        let b = self.browser.borrow();
        let visible = b.visible_tabs();
        let position = visible.iter().position(|i| *i == b.active).unwrap_or(0);
        let left = position > 0 && b.tabs[visible[position - 1]].pinned == b.tab().pinned;
        let right =
            position + 1 < visible.len() && b.tabs[visible[position + 1]].pinned == b.tab().pinned;
        vec![
            (self.language.text("Duplicate Tab", "タブを複製"), Action::Duplicate, true),
            (
                if b.tab().pinned {
                    self.language.text("Unpin Tab", "タブの固定を解除")
                } else {
                    self.language.text("Pin Tab", "タブを固定")
                },
                Action::Pin,
                true,
            ),
            (self.language.text("Move Tab Left", "タブを左へ移動"), Action::Move(-1), left),
            (self.language.text("Move Tab Right", "タブを右へ移動"), Action::Move(1), right),
            (
                self.language.text("Close Other Tabs", "ほかのタブを閉じる"),
                Action::ClosePeers(false),
                !b.peer_tabs(false).is_empty(),
            ),
            (
                self.language.text("Close Tabs to the Right", "右側のタブを閉じる"),
                Action::ClosePeers(true),
                !b.peer_tabs(true).is_empty(),
            ),
            (self.language.text("Close Tab", "タブを閉じる"), Action::Close(b.tab().id), true),
        ]
    }
    fn tab_actions_menu(&self) -> Rc<MenuButton> {
        let options = self.tab_options();
        let key = format!(
            "{}:{:?}",
            self.browser.borrow().tab().id,
            options
                .iter()
                .map(|(label, _, enabled)| (*label, *enabled))
                .collect::<Vec<_>>()
        );
        if let Some((old, menu)) = self.tab_menu.borrow().as_ref() {
            if old == &key {
                return menu.clone();
            }
        }
        let mut menu = MenuButton::new(self.language.text("Tab Actions", "タブの操作"), SymbolName::More);
        for (label, action, enabled) in options {
            if enabled {
                let pending = self.pending.clone();
                menu = menu.option(label, move || enqueue(&pending, action.clone()));
            } else {
                menu = menu.disabled_option(label);
            }
        }
        let menu = Rc::new(menu);
        *self.tab_menu.borrow_mut() = Some((key, menu.clone()));
        menu
    }
    pub(super) fn open_link_tab(&self, source: TabId, input: &str, background: bool) {
        let url = match crate::browser::normalize_address(input) {
            Ok(url) => url,
            Err(e) => {
                *self.feedback.borrow_mut() = Some(e);
                return;
            }
        };
        let (old, group) = {
            let b = self.browser.borrow();
            (
                b.tab().id,
                b.tabs
                    .iter()
                    .find(|t| t.id == source)
                    .map(|t| t.group.clone()),
            )
        };
        let Some(group) = group else {
            return;
        };
        let result = self.browser.borrow_mut().new_tab();
        match result {
            Ok(id) => {
                {
                    let mut b = self.browser.borrow_mut();
                    let active = b.active;
                    b.tabs[active].group = group;
                }
                self.lifecycle(Command::Create(id));
                if !background {
                    self.lifecycle(Command::Activate(id));
                }
                let request = self.browser.borrow_mut().navigate(&url);
                if let Ok(command) = request {
                    self.send(command);
                }
                if background {
                    let index = self
                        .browser
                        .borrow()
                        .tabs
                        .iter()
                        .position(|t| t.id == old)
                        .unwrap();
                    self.browser.borrow_mut().active = index;
                } else {
                    self.editing_address.set(false);
                    self.address_state.set_focused(false);
                }
                self.sync_address();
                self.schedule_save();
            }
            Err(e) => *self.feedback.borrow_mut() = Some(e),
        }
    }
    pub(super) fn page_command(&self, command: Command) -> bool {
        match self.engine.borrow_mut().send(command) {
            Ok(()) => true,
            Err(error) => {
                *self.feedback.borrow_mut() = Some(error);
                false
            }
        }
    }
    fn show_panel(&self, panel: Panel) {
        self.panel.set(if self.panel.get() == panel {
            Panel::None
        } else {
            panel
        });
        self.library_query.set_value(String::new());
        self.panel_scroll.reset();
    }
    pub(super) fn library_action(&self, action: Action) {
        match action {
            Action::NewGroup => {
                self.bookmark_title.set_value(String::new());
                self.panel.set(Panel::GroupEditor);
            }
            Action::CreateGroup => {
                let result = self
                    .browser
                    .borrow_mut()
                    .create_group(&self.bookmark_title.value());
                match result {
                    Ok(id) => {
                        self.lifecycle(Command::Create(id));
                        self.lifecycle(Command::Activate(id));
                        self.sync_address();
                        self.panel.set(Panel::Tabs);
                    }
                    Err(e) => *self.feedback.borrow_mut() = Some(e),
                }
            }
            Action::SelectGroup(group) => {
                let index = self
                    .browser
                    .borrow()
                    .tabs
                    .iter()
                    .position(|t| t.group == group);
                if let Some(index) = index {
                    self.select(index);
                } else if self.browser.borrow().groups.contains(&group) {
                    let result = self.browser.borrow_mut().new_tab();
                    if let Err(error) = &result {
                        *self.feedback.borrow_mut() = Some(error.clone());
                    }
                    if let Ok(id) = result {
                        let mut b = self.browser.borrow_mut();
                        let active = b.active;
                        b.tabs[active].group = group;
                        drop(b);
                        self.lifecycle(Command::Create(id));
                        self.lifecycle(Command::Activate(id));
                        self.sync_address();
                    }
                }
            }
            Action::Duplicate => {
                let result = self.browser.borrow_mut().duplicate();
                match result {
                    Ok(id) => {
                        self.lifecycle(Command::Create(id));
                        self.lifecycle(Command::Activate(id));
                        self.sync_address();
                        let url = self.browser.borrow().tab().draft.clone();
                        if !url.is_empty() {
                            self.perform(Action::Open(url));
                        } else {
                            self.focus_address();
                        }
                    }
                    Err(e) => *self.feedback.borrow_mut() = Some(e),
                }
            }
            Action::Pin => {
                self.browser.borrow_mut().toggle_pin();
                self.sync_address();
            }
            Action::Move(delta) => {
                self.browser.borrow_mut().move_tab(delta);
                self.sync_address();
            }
            Action::ClosePeers(right) => {
                let ids = self.browser.borrow().peer_tabs(right);
                for id in ids {
                    self.perform(Action::Close(id));
                }
            }
            Action::SelectTab(id) => {
                let index = self.browser.borrow().tabs.iter().position(|t| t.id == id);
                if let Some(index) = index {
                    self.select(index);
                    self.panel.set(Panel::None);
                }
            }
            Action::ReadingList => self.show_panel(Panel::ReadingList),
            Action::Downloads => self.show_panel(Panel::Downloads),
            Action::Tabs => self.show_panel(Panel::Tabs),
            Action::Settings => self.show_panel(Panel::Settings),
            Action::ToggleReading => self.browser.borrow_mut().toggle_reading(),
            Action::RemoveReading(url) => self
                .browser
                .borrow_mut()
                .reading_list
                .retain(|e| e.url != url),
            Action::SearchProvider(value) => {
                self.browser.borrow_mut().search = match value {
                    1 => SearchProvider::Google,
                    2 => SearchProvider::DuckDuckGo,
                    3 => SearchProvider::Bing,
                    _ => SearchProvider::None,
                }
            }
            Action::ToggleRestore => {
                let mut b = self.browser.borrow_mut();
                b.restore_session = !b.restore_session;
            }
            Action::AddBookmark | Action::EditBookmark(_) => {
                let entry = if let Action::EditBookmark(url) = &action {
                    self.browser
                        .borrow()
                        .bookmarks
                        .iter()
                        .find(|e| &e.url == url)
                        .cloned()
                } else {
                    self.browser.borrow().tab().document.clone()
                };
                *self.bookmark_original.borrow_mut() = if matches!(action, Action::EditBookmark(_))
                {
                    entry.as_ref().map(|e| e.url.clone())
                } else {
                    None
                };
                self.bookmark_title
                    .set_value(entry.as_ref().map(|e| e.title.clone()).unwrap_or_default());
                self.bookmark_url
                    .set_value(entry.map(|e| e.url).unwrap_or_default());
                self.panel.set(Panel::BookmarkEditor);
            }
            Action::SaveBookmark => {
                let result = self
                    .browser
                    .borrow_mut()
                    .add_bookmark(&self.bookmark_title.value(), &self.bookmark_url.value());
                match result {
                    Ok(()) => {
                        let url =
                            crate::browser::normalize_address(&self.bookmark_url.value()).unwrap();
                        if let Some(old) = self.bookmark_original.borrow_mut().take() {
                            if old != url {
                                self.browser.borrow_mut().bookmarks.retain(|e| e.url != old);
                            }
                        }
                        self.panel.set(Panel::Bookmarks);
                    }
                    Err(e) => *self.feedback.borrow_mut() = Some(e),
                }
            }
            Action::Find => {
                let b = self.browser.borrow();
                if self.engine.borrow().available()
                    && self.engine.borrow().features().find
                    && b.document_id() != 0
                {
                    self.editing_address.set(false);
                    self.address_state.set_focused(false);
                    self.focus_address.set(false);
                    self.address_ready.set(None);
                    self.address_bounds.set(None);
                    self.finding.set(true);
                    self.find_focus.set(true);
                    self.find_ready.set(None);
                    self.find_text.set_focused(true);
                } else {
                    *self.feedback.borrow_mut() =
                        Some(self.language.text("Find on Page requires a connected engine and a loaded page.", "ページを読み込んでから、ページ内検索を行ってください。").into());
                }
            }
            Action::FindNext(backwards) => {
                let b = self.browser.borrow();
                if !self.engine.borrow().features().find || b.document_id() == 0 {
                    return;
                }
                let text = self.find_text.value();
                if text.is_empty() {
                    drop(b);
                    self.library_action(Action::CloseFind);
                    return;
                }
                let request = self.next_find.get();
                let Some(next) = request.checked_add(1) else {
                    return;
                };
                self.next_find.set(next);
                let command = Command::Find {
                    tab: b.tab().id,
                    document: b.document_id(),
                    request,
                    text: text.chars().take(4096).collect(),
                    backwards,
                };
                drop(b);
                if self.page_command(command) {
                    let mut b = self.browser.borrow_mut();
                    let active = b.active;
                    b.tabs[active].find = Some((request, 0, 0));
                    b.tabs[active].find_pending = true;
                }
            }
            Action::CloseFind => {
                {
                    let mut b = self.browser.borrow_mut();
                    let active = b.active;
                    b.tabs[active].find = None;
                    b.tabs[active].find_pending = false;
                }
                self.finding.set(false);
                self.find_focus.set(false);
                self.find_ready.set(None);
                self.find_text.set_focused(false);
                let b = self.browser.borrow();
                if b.document_id() != 0 && self.engine.borrow().features().find {
                    let command = Command::ClearFind {
                        tab: b.tab().id,
                        document: b.document_id(),
                    };
                    drop(b);
                    self.page_command(command);
                }
            }
            Action::Reader | Action::Print => {
                let b = self.browser.borrow();
                let features = self.engine.borrow().features();
                if b.document_id() == 0 || !self.engine.borrow().available() {
                    return;
                }
                let command = if action == Action::Reader && features.reader {
                    Command::ToggleReader {
                        tab: b.tab().id,
                        document: b.document_id(),
                    }
                } else if action == Action::Print && features.printing {
                    Command::Print {
                        tab: b.tab().id,
                        document: b.document_id(),
                    }
                } else {
                    return;
                };
                drop(b);
                self.page_command(command);
            }
            Action::Zoom(delta) => {
                let b = self.browser.borrow();
                if !self.engine.borrow().features().zoom || b.document_id() == 0 {
                    return;
                }
                let percent = if delta == 0 {
                    100
                } else {
                    (b.tab().zoom as i16 + delta).clamp(50, 300) as u16
                };
                let command = Command::SetZoom {
                    tab: b.tab().id,
                    document: b.document_id(),
                    percent,
                };
                drop(b);
                if self.page_command(command) {
                    let mut b = self.browser.borrow_mut();
                    let active = b.active;
                    b.tabs[active].zoom = percent;
                }
            }
            Action::AcceptDownload(id) | Action::CancelDownload(id) => {
                if !self.engine.borrow().available() || !self.engine.borrow().features().downloads {
                    return;
                }
                let accept = matches!(action, Action::AcceptDownload(_));
                let valid = self.browser.borrow().downloads.iter().any(|d| {
                    d.id == id
                        && if accept {
                            d.state == DownloadState::Offered
                        } else {
                            matches!(d.state, DownloadState::Offered | DownloadState::Active)
                        }
                });
                if valid
                    && self.page_command(if accept {
                        Command::AcceptDownload(id)
                    } else {
                        Command::CancelDownload(id)
                    })
                {
                    if let Some(d) = self
                        .browser
                        .borrow_mut()
                        .downloads
                        .iter_mut()
                        .find(|d| d.id == id)
                    {
                        d.state = if accept {
                            DownloadState::Active
                        } else {
                            DownloadState::Cancelled
                        };
                    }
                }
            }
            Action::ClearDownloads => self
                .browser
                .borrow_mut()
                .downloads
                .retain(|d| matches!(d.state, DownloadState::Offered | DownloadState::Active)),
            _ => {}
        }
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        self.persist();
    }
}
impl BrowserView {
    pub(super) fn library_panel(&self) -> VStack {
        let panel = self.core.panel.get();
        let title = match panel {
            Panel::Bookmarks => self.core.language.text("Bookmarks", "ブックマーク"),
            Panel::History => self.core.language.text("History", "履歴"),
            Panel::ReadingList => self.core.language.text("Reading List", "リーディングリスト"),
            Panel::Tabs => self.core.language.text("Tabs", "タブ"),
            Panel::Downloads => self.core.language.text("Downloads", "ダウンロード"),
            Panel::Settings => self.core.language.text("Browser Settings", "ブラウザー設定"),
            Panel::BookmarkEditor => self.core.language.text("Bookmark", "ブックマーク"),
            Panel::GroupEditor => self.core.language.text("New Tab Group", "新しいタブグループ"),
            Panel::None => "",
        };
        let mut toolbar = ActionToolbar::new(self.core.panel_toolbar.clone())
            .title(title)
            .trailing(
                Action::ClosePanel,
                self.core
                    .icon(self.core.language.text("Close Sidebar", "サイドバーを閉じる"), SymbolName::X, Action::ClosePanel),
            );
        if panel == Panel::Bookmarks {
            toolbar = toolbar.leading(
                Action::AddBookmark,
                self.core
                    .icon(self.core.language.text("Add Bookmark", "ブックマークを追加"), SymbolName::Plus, Action::AddBookmark),
            );
        }
        if panel == Panel::History {
            toolbar = toolbar.leading(
                Action::ClearHistory,
                self.core
                    .button(self.core.language.text("Clear", "消去"), None, Action::ClearHistory)
                    .enabled(!self.core.browser.borrow().history.is_empty()),
            );
        }
        let mut body = VStack::new()
            .alignment(StackAlignment::Stretch)
            .gap(StackGap::Small);
        if panel == Panel::ReadingList {
            let b = self.core.browser.borrow();
            let saved = b
                .tab()
                .document
                .as_ref()
                .is_some_and(|e| b.reading_list.iter().any(|r| r.url == e.url));
            body = body.child(
                self.core
                    .button(
                        if saved {
                            self.core.language.text("Remove Current Page", "現在のページを削除")
                        } else {
                            self.core.language.text("Add Current Page", "現在のページを追加")
                        },
                        None,
                        Action::ToggleReading,
                    )
                    .enabled(b.document_id() != 0),
            );
        }
        match panel {
            Panel::GroupEditor => {
                body = body
                    .child(Text::label(self.core.language.text("Group name", "グループ名")))
                    .child(
                        TextField::with_interaction(self.core.bookmark_title.clone())
                            .placeholder(self.core.language.text("Work, Research, …", "仕事、調べものなど")),
                    )
                    .child(
                        self.core
                            .button(self.core.language.text("Create Tab Group", "タブグループを作成"), None, Action::CreateGroup)
                            .style(ButtonStyle::Primary),
                    );
            }
            Panel::BookmarkEditor => {
                body = body
                    .child(Text::label(self.core.language.text("Name", "名前")))
                    .child(
                        TextField::with_interaction(self.core.bookmark_title.clone())
                            .placeholder(self.core.language.text("Bookmark name", "ブックマーク名")),
                    )
                    .child(Text::label(self.core.language.text("Address", "アドレス")))
                    .child(
                        TextField::with_interaction(self.core.bookmark_url.clone())
                            .placeholder("https://example.org"),
                    )
                    .child(
                        self.core
                            .button(self.core.language.text("Save Bookmark", "ブックマークを保存"), None, Action::SaveBookmark)
                            .style(ButtonStyle::Primary),
                    );
            }
            Panel::Settings => {
                let b = self.core.browser.borrow();
                let mut provider = Picker::new(b.search.label(self.core.language));
                for (index, search) in [SearchProvider::None, SearchProvider::Google, SearchProvider::DuckDuckGo, SearchProvider::Bing]
                    .into_iter()
                    .enumerate()
                {
                    let pending = self.core.pending.clone();
                    provider = provider.option(search.label(self.core.language), move || {
                        enqueue(&pending, Action::SearchProvider(index as u8))
                    });
                }
                body=body.child(Text::label(self.core.language.text("Search engine", "検索エンジン"))).child(provider)
                    .child(Text::caption(self.core.language.text("Searches are sent only when you submit. No online suggestions are requested.", "検索を実行したときだけ入力内容を送信します。")).tone(TextTone::Secondary))
                    .child(self.core.button(if b.restore_session {self.core.language.text("Restore Previous Tabs: On", "前回のタブを復元する")} else {self.core.language.text("Restore Previous Tabs: Off", "前回のタブを復元しない")},None,Action::ToggleRestore))
                    .child(Text::caption(self.core.language.text("Saved tabs reopen as addresses. A page is loaded only by the connected browsing engine.", "保存したタブのアドレスを復元します。ページの読み込みにはブラウザーエンジンへの接続が必要です。")).tone(TextTone::Secondary));
            }
            Panel::Downloads => {
                body=body.child(Text::caption(self.core.language.text("Downloads require a connected engine. File saving uses the system file broker.", "ダウンロードにはブラウザーエンジンへの接続が必要です。")).tone(TextTone::Secondary));
                let b = self.core.browser.borrow();
                for download in b.downloads.iter().rev() {
                    let status = match &download.state {
                        DownloadState::Offered => self.core.language.text("Ready to download", "ダウンロードできます").into(),
                        DownloadState::Active => match (self.core.language, download.total) {
                            (Language::English, Some(total)) => format!("{} of {total} bytes received", download.received),
                            (Language::English, None) => format!("{} bytes received", download.received),
                            (Language::Japanese, Some(total)) => format!("{total} バイト中 {} バイト受信", download.received),
                            (Language::Japanese, None) => format!("{} バイト受信", download.received),
                        },
                        DownloadState::Finished => self.core.language.text("Complete", "完了").into(),
                        DownloadState::Failed(e) => format!("{}\n{e}", self.core.language.text("Download failed", "ダウンロードに失敗しました")),
                        DownloadState::Cancelled => self.core.language.text("Cancelled", "キャンセル済み").into(),
                    };
                    body = body
                        .child(Text::label(&download.name))
                        .child(
                            Text::caption(&download.url)
                                .single_line(true)
                                .tone(TextTone::Secondary),
                        )
                        .child(Text::caption(status));
                    match download.state {
                        DownloadState::Offered => {
                            body = body.child(
                                self.core
                                    .button(self.core.language.text("Save…", "保存…"), None, Action::AcceptDownload(download.id))
                                    .enabled(self.core.engine.borrow().features().downloads),
                            );
                        }
                        DownloadState::Active => {
                            if let Some(total) = download.total.filter(|t| *t > 0) {
                                body = body.child(ProgressBar::new(
                                    download.received as f32 / total as f32,
                                ));
                            }
                        }
                        _ => {}
                    }
                    if matches!(
                        download.state,
                        DownloadState::Offered | DownloadState::Active
                    ) {
                        body = body.child(self.core.button(
                            self.core.language.text("Cancel", "キャンセル"),
                            None,
                            Action::CancelDownload(download.id),
                        ));
                    }
                }
                if b.downloads.is_empty() {
                    body = body.child(Text::body(self.core.language.text("No downloads.", "ダウンロードはありません。")));
                }
                body = body.child(
                    self.core
                        .button(self.core.language.text("Clear Finished", "完了済みを消去"), None, Action::ClearDownloads),
                );
            }
            _ => {
                if panel == Panel::Tabs {
                    let b = self.core.browser.borrow();
                    let mut groups = Picker::new(self.core.group_label(&b.tab().group));
                    for group in &b.groups {
                        let pending = self.core.pending.clone();
                        let group = group.clone();
                        groups = groups.option(self.core.group_label(&group).to_owned(), move || {
                            enqueue(&pending, Action::SelectGroup(group.clone()))
                        });
                    }
                    body = body
                        .child(
                            HStack::new()
                                .gap(StackGap::Small)
                                .child(groups.layout().flex_grow(1.0))
                                .child(self.core.tab_actions_menu()),
                        )
                        .child(self.core.button(self.core.language.text("New Tab Group…", "タブグループを追加…"), None, Action::NewGroup));
                }
                body = body.child(
                    TextField::with_interaction(self.core.library_query.clone())
                        .placeholder(self.core.language.text("Search this list", "一覧を検索")),
                );
                let query = self.core.library_query.value().to_lowercase();
                let b = self.core.browser.borrow();
                let entries: Vec<(Entry, Action)> = if panel == Panel::Tabs {
                    b.tabs
                        .iter()
                        .filter(|t| t.group == b.tab().group)
                        .map(|t| {
                            (
                                Entry {
                                    title: format!(
                                        "{}{}",
                                        if t.pinned { self.core.language.text("Pinned · ", "固定済み · ") } else { "" },
                                        t.title(self.core.language)
                                    ),
                                    url: t
                                        .document
                                        .as_ref()
                                        .map(|e| e.url.clone())
                                        .unwrap_or_else(|| t.draft.clone()),
                                },
                                Action::SelectTab(t.id),
                            )
                        })
                        .collect()
                } else {
                    let entries = match panel {
                        Panel::ReadingList => &b.reading_list,
                        Panel::History => &b.history,
                        _ => &b.bookmarks,
                    };
                    let mut entries = entries.clone();
                    if panel == Panel::History {
                        entries.reverse();
                    }
                    entries
                        .into_iter()
                        .map(|e| {
                            let action = Action::Open(e.url.clone());
                            (e, action)
                        })
                        .collect()
                };
                let mut count = 0;
                for (entry, action) in entries.into_iter().filter(|(e, _)| {
                    query.is_empty()
                        || e.title.to_lowercase().contains(&query)
                        || e.url.to_lowercase().contains(&query)
                }) {
                    count += 1;
                    let pending = self.core.pending.clone();
                    let key = format!("{title}:{}", entry.url);
                    let interaction = self.core.rows.borrow_mut().entry(key).or_default().clone();
                    let mut row = HStack::new().gap(StackGap::ExtraSmall).child(
                        ListRow::with_interaction(interaction, &entry.title)
                            .subtitle(&entry.url)
                            .single_line(true)
                            .on_select(move || enqueue(&pending, action.clone()))
                            .layout()
                            .flex_grow(1.0),
                    );
                    if panel == Panel::Bookmarks {
                        row = row
                            .child(
                                self.core
                                    .navigation_icon(
                                        self.core.language.text("Edit Bookmark", "ブックマークを編集"),
                                        SymbolName::Pencil,
                                        Action::EditBookmark(entry.url.clone()),
                                    )
                                    .layout()
                                    .flex_shrink(0.0),
                            )
                            .child(
                                self.core
                                    .navigation_icon(
                                        self.core.language.text("Remove Bookmark", "ブックマークを削除"),
                                        SymbolName::X,
                                        Action::RemoveBookmark(entry.url),
                                    )
                                    .layout()
                                    .flex_shrink(0.0),
                            );
                    } else if panel == Panel::ReadingList {
                        row = row.child(
                            self.core
                                .navigation_icon(
                                    self.core.language.text("Remove from Reading List", "リーディングリストから削除"),
                                    SymbolName::X,
                                    Action::RemoveReading(entry.url),
                                )
                                .layout()
                                .flex_shrink(0.0),
                        );
                    }
                    body = body.child(row);
                }
                if count == 0 {
                    body = body.child(
                        Text::body(if query.is_empty() {
                            self.core.language.text("Nothing saved here yet.", "保存済みのページはありません。")
                        } else {
                            self.core.language.text("No matching pages.", "一致するページはありません。")
                        })
                        .tone(TextTone::Secondary),
                    );
                }
            }
        }
        VStack::new()
            .alignment(StackAlignment::Stretch)
            .gap(StackGap::None)
            .child(Toolbar::new(toolbar))
            .child(
                Scroll::new(self.core.panel_scroll.clone())
                    .content(Padding::all(Theme::current().spacing.small).content(body))
                    .layout()
                    .flex_grow(1.0),
            )
    }
    pub(super) fn start_page(&self) -> Box<dyn View> {
        let b = self.core.browser.borrow();
        let mut content = VStack::new()
            .alignment(StackAlignment::Stretch)
            .gap(StackGap::Medium)
            .child(Text::styled(self.core.language.text("Start Page", "スタートページ"), TextRole::TitleLarge))
            .child(self.core.button(
                self.core.language.text("Search or Enter Address", "検索またはアドレスを入力"),
                Some(SymbolName::Search),
                Action::EditAddress,
            ));
        if !b.tab().draft.is_empty() {
            content = content
                .child(self.core.button(
                    self.core.language.text("Open Saved Page", "保存したページを開く"),
                    None,
                    Action::Open(b.tab().draft.clone()),
                ))
                .child(
                    Text::caption(&b.tab().draft)
                        .single_line(true)
                        .tone(TextTone::Secondary),
                );
        }
        content = content.child(
            HStack::new()
                .gap(StackGap::Small)
                .child(self.core.button(self.core.language.text("Bookmarks", "ブックマーク"), None, Action::Bookmarks))
                .child(self.core.button(self.core.language.text("Reading List", "リーディングリスト"), None, Action::ReadingList))
                .child(self.core.button(self.core.language.text("History", "履歴"), None, Action::History)),
        );
        if b.bookmarks.is_empty() {
            content = content
                .child(Text::body(self.core.language.text("Keep your favourite websites here.", "よく見るサイトをここに保存できます。")).tone(TextTone::Secondary))
                .child(self.core.button(
                    self.core.language.text("Add a Bookmark…", "ブックマークを追加…"),
                    Some(SymbolName::Plus),
                    Action::AddBookmark,
                ));
        } else {
            for entry in b.bookmarks.iter().take(8) {
                let pending = self.core.pending.clone();
                let url = entry.url.clone();
                content = content.child(
                    ListRow::with_interaction(
                        self.core
                            .rows
                            .borrow_mut()
                            .entry(format!("start:{}", entry.url))
                            .or_default()
                            .clone(),
                        &entry.title,
                    )
                    .subtitle(&entry.url)
                    .single_line(true)
                    .on_select(move || enqueue(&pending, Action::Open(url.clone()))),
                );
            }
        }
        if !self.core.engine.borrow().available() {
            content = content.child(
                Text::caption(self.core.language.text("The browsing engine is not connected. Pages cannot load yet.", "ブラウザーエンジンに接続してから、ページを開いてください。"))
                    .tone(TextTone::Secondary),
            );
        }
        Box::new(Scroll::vertical(ContentArea::pane(content)))
    }
    pub(super) fn find_bar(&self) -> Toolbar<HStack> {
        let field = FindInput(self.core.clone());
        let b = self.core.browser.borrow();
        let status = if b.tab().find_pending {
            self.core.language.text("Searching…", "検索中…").into()
        } else {
            b.tab()
                .find
                .map(|(_, current, total)| {
                    if total == 0 {
                        self.core.language.text("No matches", "一致する項目はありません").into()
                    } else {
                        match self.core.language {
                            Language::English => format!("{current} of {total}"),
                            Language::Japanese => format!("{total}件中{current}件目"),
                        }
                    }
                })
                .unwrap_or_else(|| self.core.language.text("Press Return to find", "Enterキーで検索").into())
        };
        Toolbar::new(
            HStack::new()
                .gap(StackGap::Small)
                .child(field.layout().flex_grow(1.0))
                .child(Text::caption(status))
                .child(self.core.navigation_icon(
                    self.core.language.text("Previous Match", "前の一致箇所"),
                    SymbolName::ArrowBackward,
                    Action::FindNext(true),
                ))
                .child(self.core.navigation_icon(
                    self.core.language.text("Next Match", "次の一致箇所"),
                    SymbolName::ArrowForward,
                    Action::FindNext(false),
                ))
                .child(
                    self.core
                        .navigation_icon(self.core.language.text("Close Find", "ページ内検索を閉じる"), SymbolName::X, Action::CloseFind),
                ),
        )
    }
}

struct FindInput(Rc<Core>);
impl FindInput {
    fn field(&self) -> TextField {
        let pending = self.0.pending.clone();
        TextField::with_interaction(self.0.find_text.clone())
            .placeholder(self.0.language.text("Find on page", "ページ内を検索"))
            .on_submit(move || enqueue(&pending, Action::FindNext(false)))
    }
}
impl View for FindInput {
    fn measure(&self, c: Constraints, m: &mut MeasureContext<'_>) -> Size {
        self.field().measure(c, m)
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        if self.0.find_focus.get() {
            self.0.find_text.set_focused(true);
            self.0.find_ready.set(Some(b));
        }
        self.field().paint(b, c);
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        self.field().handle_event(b, e, c)
    }
}

impl BrowserView {
    /// Local saved-page suggestions; no remote autocomplete or background request.
    pub(super) fn suggestions(
        &self,
        window: Rect,
        context: &mut MeasureContext<'_>,
    ) -> Option<(Rect, Popover<Scroll>)> {
        if !self.core.editing_address.get() {
            return None;
        }
        let anchor = self.core.address_bounds.get()?;
        let query = self.core.address_state.value().trim().to_lowercase();
        if query.is_empty() {
            return None;
        }
        let b = self.core.browser.borrow();
        let mut seen = std::collections::HashSet::new();
        let entries: Vec<_> = b
            .bookmarks
            .iter()
            .chain(b.history.iter().rev())
            .chain(b.reading_list.iter())
            .filter(|e| {
                (e.title.to_lowercase().contains(&query) || e.url.to_lowercase().contains(&query))
                    && seen.insert(e.url.clone())
            })
            .take(6)
            .cloned()
            .collect();
        if entries.is_empty() {
            return None;
        }
        let theme = context.theme;
        let mut rows = VStack::new()
            .alignment(StackAlignment::Stretch)
            .gap(StackGap::None);
        for entry in entries {
            let pending = self.core.pending.clone();
            let url = entry.url.clone();
            let interaction = self
                .core
                .rows
                .borrow_mut()
                .entry(format!("suggest:{}", entry.url))
                .or_default()
                .clone();
            rows = rows.child(
                ListRow::with_interaction(interaction, &entry.title)
                    .subtitle(&entry.url)
                    .single_line(true)
                    .on_select(move || enqueue(&pending, Action::Open(url.clone()))),
            );
        }
        let margin = theme.spacing.small;
        let width = anchor
            .size
            .width
            .max(theme.layout.popover_width)
            .min((window.size.width - margin * 2.).max(0.));
        let x = anchor
            .origin
            .x
            .min(window.origin.x + window.size.width - margin - width)
            .max(window.origin.x + margin);
        let y = anchor.origin.y + anchor.size.height + theme.spacing.extra_small;
        let available = (window.origin.y + window.size.height - margin - y).max(0.);
        if available < theme.controls.height {
            return None;
        }
        let measured = rows.measure(
            Constraints::loose(Size::new(
                (width - theme.popover.padding * 2.).max(0.),
                available,
            )),
            context,
        );
        let height = (measured.height + theme.popover.padding * 2.).min(available);
        Some((
            Rect::new(x, y, width, height),
            Popover::new().content(Scroll::new(self.core.suggestions_scroll.clone()).content(rows)),
        ))
    }
}

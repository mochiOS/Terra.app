//! Main-thread file panels; only owned, broker-selected documents reach the worker.
use super::*;
use appcore::{DocumentFile, OpenPanel, OpenPanelOptions, SavePanel, SavePanelOptions};
use std::cell::RefCell;
pub(super) const LIMIT: usize = 64 * 1024 * 1024;
enum Prompt {
    Upload {
        panel: OpenPanel,
        tab: TabId,
        id: u64,
        selected: Rc<Cell<bool>>,
    },
    Download {
        panel: SavePanel,
        id: u64,
        cancelled: Rc<Cell<bool>>,
    },
}
#[derive(Default)]
pub(super) struct Prompts {
    current: RefCell<Option<Prompt>>,
}
impl Prompts {
    pub fn visible(&self) -> bool {
        self.current.borrow().is_some()
    }
    pub fn upload(&self, tab: TabId, id: u64, sender: SyncSender<Request>) -> Result<(), String> {
        if self.visible() {
            return Err("Finish the current file selection first.".into());
        }
        let selected = Rc::new(Cell::new(false));
        let accepted = selected.clone();
        let panel = OpenPanel::with_file(
            OpenPanelOptions {
                title: "Choose a File to Upload".into(),
                ..Default::default()
            },
            move |file| {
                sender
                    .try_send(Request::FileChosen(tab, id, Some(file)))
                    .map_err(|_| "WebKit is busy. Try again.".to_owned())?;
                accepted.set(true);
                Ok(())
            },
        );
        panel.show();
        *self.current.borrow_mut() = Some(Prompt::Upload {
            panel,
            tab,
            id,
            selected,
        });
        Ok(())
    }
    pub fn download(&self, id: u64, name: &str, sender: SyncSender<Request>) -> Result<(), String> {
        if self.visible() {
            return Err("Finish the current file selection first.".into());
        }
        let cancelled = Rc::new(Cell::new(false));
        let cancel = cancelled.clone();
        let name: String = name
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, '/' | '\\'))
            .take(128)
            .collect();
        let panel = SavePanel::with_file_and_cancel(
            SavePanelOptions {
                title: "Save Download".into(),
                suggested_name: if name.is_empty() {
                    "Download".into()
                } else {
                    name
                },
                ..Default::default()
            },
            move |file| {
                sender
                    .try_send(Request::DownloadChosen(id, Some(file)))
                    .map_err(|_| "WebKit is busy. Try again.".to_owned())
            },
            move || {
                cancel.set(true);
            },
        );
        panel.show();
        *self.current.borrow_mut() = Some(Prompt::Download {
            panel,
            id,
            cancelled,
        });
        Ok(())
    }
    pub fn paint(
        &self,
        bounds: Rect,
        context: &mut PaintContext<'_>,
        sender: &SyncSender<Request>,
    ) {
        let mut current = self.current.borrow_mut();
        let closed = match current.as_ref() {
            Some(Prompt::Upload {
                panel,
                tab,
                id,
                selected,
            }) => {
                panel.paint(bounds, context);
                if !panel.is_visible() && !selected.get() {
                    // Retry cancellation if the bounded worker queue is busy.
                    if sender
                        .try_send(Request::FileChosen(*tab, *id, None))
                        .is_err()
                    {
                        context.request_redraw_in_at(bounds, Instant::now() + TICK);
                        return;
                    }
                }
                !panel.is_visible()
            }
            Some(Prompt::Download {
                panel,
                id,
                cancelled,
            }) => {
                panel.paint(bounds, context);
                if !panel.is_visible()
                    && cancelled.get()
                    && sender.try_send(Request::DownloadChosen(*id, None)).is_err()
                {
                    context.request_redraw_in_at(bounds, Instant::now() + TICK);
                    return;
                }
                !panel.is_visible()
            }
            None => false,
        };
        if closed {
            *current = None;
        }
    }
    pub fn event(
        &self,
        bounds: Rect,
        event: &ViewEvent,
        context: &mut EventContext<'_>,
    ) -> EventResult {
        match self.current.borrow().as_ref() {
            Some(Prompt::Upload { panel, .. }) => {
                panel.handle_event(bounds, event, context);
                EventResult::Consumed
            }
            Some(Prompt::Download { panel, .. }) => {
                panel.handle_event(bounds, event, context);
                EventResult::Consumed
            }
            None => EventResult::Ignored,
        }
    }
}
pub(super) struct Overlay {
    pub prompts: Rc<Prompts>,
    pub sender: SyncSender<Request>,
}
impl View for Overlay {
    fn paint(&self, bounds: Rect, context: &mut PaintContext<'_>) {
        self.prompts.paint(bounds, context, &self.sender);
    }
    fn handle_event(
        &self,
        bounds: Rect,
        event: &ViewEvent,
        context: &mut EventContext<'_>,
    ) -> EventResult {
        self.prompts.event(bounds, event, context)
    }
}
/// A download is complete only after its broker-selected destination is durable.
pub(super) unsafe fn save_download(
    api: &Api,
    context: *mut c_void,
    id: u64,
    file: &DocumentFile,
) -> Result<(), String> {
    let read = api
        .download_read
        .ok_or("This WebKit build cannot read downloads.")?;
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 65536];
    loop {
        let mut count = 0;
        let status = unsafe {
            read(
                context,
                id,
                bytes.len() as u64,
                chunk.as_mut_ptr(),
                chunk.len(),
                &mut count,
            )
        };
        if status != 0 || count > chunk.len() || bytes.len() + count > LIMIT {
            return Err("The download could not be read or exceeds the 64 MiB limit.".into());
        }
        if count == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..count]);
    }
    file.replace_contents(&bytes)
        .map_err(|e| format!("The download could not be saved: {e}"))
}

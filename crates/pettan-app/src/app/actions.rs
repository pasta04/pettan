//! Shortcuts and menu items (spec 05 §7.5, §7.6): closing with the unsaved-changes
//! confirmation, export and the save dialog, copy and paste. Pure: what needs a dialog,
//! a menu or the clipboard is returned as an [`Effect`] for the window.

use super::{App, Request};
use crate::clipboard::{self, MAX_COPY_PIXELS};
use crate::jobs::{ImageDone, ImageTask};
use crate::ui::actions::{Action, ExportFormat};
use crate::ui::input::{AfterExport, Effect, SaveRequest};
use crate::ui::menu::{self, MenuState};
use crate::ui::toolbar::ToolButton;
use crate::ui::TabKey;
use pettan_core::command::{Command, TabDirection, ZoomMode};
use pettan_core::geom::Point;
use pettan_core::history::Origin;
use pettan_core::image::Image;
use pettan_core::model::DocId;

use pettan_core::render::{render, OutFormat, Quality, RenderRequest};
use pettan_core::{Error, ErrorCode};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

/// Name of a layer made by pasting a bitmap.
pub const PASTED_LAYER_NAME: &str = "貼り付け";

/// What a copy or paste task on a worker is for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ImageTaskKind {
    Copy { dpi: (f64, f64) },
    PasteAsTab { dpi: (f64, f64) },
    PasteAsLayer { doc: DocId },
}

/// What the clipboard held, read by the window (spec 05 §7.6: `CF_DIBV5` → `CF_DIB` →
/// `CF_HDROP`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardData {
    Dib(Vec<u8>),
    Files(Vec<PathBuf>),
    Empty,
}

/// How closing the window goes (spec 05 §7.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuitPlan {
    /// Nothing unsaved.
    Close,
    /// One unsaved tab: the same question as closing that tab.
    ConfirmOne(DocId),
    /// Several: "未保存のタブが n 個あります。破棄して終了しますか?"
    ConfirmMany(usize),
}

impl App {
    fn ui(&mut self, command: Command) {
        self.dispatch(Request::new(command, Origin::Ui));
    }

    pub fn menu_state(&self) -> MenuState {
        let doc = self.session.active.and_then(|id| self.session.doc(id));
        MenuState {
            has_doc: doc.is_some(),
            tabs: self.session.docs.len(),
            can_undo: doc.is_some_and(|d| d.history.can_undo()),
            can_redo: doc.is_some_and(|d| d.history.can_redo()),
            compare: self.view.compare,
            show_regions: self.view.show_regions,
            tool: Some(self.view.tool),
        }
    }

    /// The "≡" button: the main menu below it (spec 05 §7.2, §7.6).
    pub fn main_menu(&self) -> Effect {
        let b = self.layout().menu_button;
        Effect::Menu {
            entries: menu::main_menu(&self.menu_state()),
            at: Point::new(b.x, b.bottom()),
        }
    }

    /// Carries out a shortcut or a menu item.
    pub fn run_action(&mut self, action: Action) -> Option<Effect> {
        let active = self.session.active;
        let zoom = |mode| Command::SetZoom {
            mode: Some(mode),
            value: None,
        };
        let cmd = match action {
            Action::Open => return Some(Effect::OpenDialog),
            Action::About => return Some(Effect::About),
            Action::PasteAsTab => return Some(Effect::Paste { as_layer: false }),
            Action::PasteAsLayer => {
                return Some(Effect::Paste {
                    as_layer: active.is_some(),
                })
            }
            Action::ToggleCompare => Command::SetCompare {
                on: !self.view.compare,
            },
            Action::ToggleRegions => {
                self.toggle_regions();
                return None;
            }
            // The toolbar's operations: the same path as its buttons and keys (spec 05 §7.3).
            Action::Tool(tool) => return self.toolbar_action(ToolButton::Tool(tool)),
            Action::RotateCw => return self.toolbar_action(ToolButton::RotateRight),
            Action::RotateCcw => return self.toolbar_action(ToolButton::RotateLeft),
            Action::FlipHorizontal => return self.toolbar_action(ToolButton::FlipHorizontal),
            Action::FlipVertical => return self.toolbar_action(ToolButton::FlipVertical),
            Action::AutoExtract => return self.toolbar_action(ToolButton::AutoExtract),
            Action::AutoStraighten => return self.toolbar_action(ToolButton::AutoStraighten),
            Action::CloseAllTabs => {
                for p in self.pending_opens() {
                    self.cancel_open(p.job);
                }
                let all = self.session.docs.iter().map(|d| d.id).collect();
                return self.close_tabs(all);
            }
            Action::CloseThisTab(id) => return self.close_tabs(vec![id]),
            Action::CloseOtherTabs(id) => {
                let others = self
                    .session
                    .docs
                    .iter()
                    .map(|d| d.id)
                    .filter(|&d| d != id)
                    .collect();
                return self.close_tabs(others);
            }
            Action::ExportTab(id) => {
                return self
                    .save_request(id, AfterExport::Nothing)
                    .map(Effect::SaveDialog)
            }
            Action::NextTab | Action::PrevTab if self.session.docs.len() < 2 => return None,
            Action::NextTab => Command::SwitchTab {
                direction: TabDirection::Next,
            },
            Action::PrevTab => Command::SwitchTab {
                direction: TabDirection::Prev,
            },
            Action::NthTab(i) => Command::ActivateDocument {
                document_id: self.session.docs.get(i)?.id,
            },
            Action::RenameLayer(id) => {
                self.start_rename(id);
                return None;
            }
            Action::DeleteLayer(layer_id) => Command::DeleteLayer {
                document_id: None,
                layer_id,
            },
            Action::SetBlend(layer_id, blend) => Command::UpdateLayer {
                document_id: None,
                layer_id,
                name: None,
                visible: None,
                opacity: None,
                blend: Some(blend),
                transform: None,
                index: None,
            },
            // Everything below needs a tab; without one it does nothing (and shows no error).
            _ if active.is_none() => return None,
            Action::CloseTab => return self.close_tab(TabKey::Doc(active?)),
            Action::ExportDialog => {
                return self
                    .save_request(active?, AfterExport::Nothing)
                    .map(Effect::SaveDialog)
            }
            Action::QuickExport => return self.quick_export(),
            Action::Undo | Action::Redo => {
                let doc = self.session.doc(active?)?;
                let undo = action == Action::Undo;
                if !(if undo {
                    doc.history.can_undo()
                } else {
                    doc.history.can_redo()
                }) {
                    return None;
                }
                if undo {
                    Command::Undo { document_id: None }
                } else {
                    Command::Redo { document_id: None }
                }
            }
            Action::Copy => {
                self.copy();
                return None;
            }
            Action::ZoomFit => zoom(ZoomMode::Fit),
            Action::ZoomActual => zoom(ZoomMode::Actual),
            Action::ZoomIn => zoom(ZoomMode::In),
            Action::ZoomOut => zoom(ZoomMode::Out),
        };
        self.ui(cmd);
        None
    }

    fn toolbar_action(&mut self, b: ToolButton) -> Option<Effect> {
        self.press_button(b);
        None
    }

    /// Closes a tab, or cancels a loading one (spec 05 §7.2). An unsaved tab asks first.
    pub fn close_tab(&mut self, key: TabKey) -> Option<Effect> {
        match key {
            TabKey::Doc(id) => self.close_tabs(vec![id]),
            TabKey::Loading(job) => {
                self.cancel_open(job);
                None
            }
        }
    }

    /// Closes the saved tabs among `ids` at once; the unsaved ones need the confirmation
    /// dialog, one after another (spec 05 §7.6).
    pub fn close_tabs(&mut self, ids: Vec<DocId>) -> Option<Effect> {
        let mut unsaved = Vec::new();
        for id in ids {
            match self.session.doc(id) {
                Some(d) if d.dirty() => unsaved.push(id),
                Some(_) => self.ui(Command::CloseDocument {
                    document_id: Some(id),
                    discard: false,
                }),
                None => {}
            }
        }
        (!unsaved.is_empty()).then_some(Effect::ConfirmClose(unsaved))
    }

    /// "破棄" in the unsaved-changes dialog.
    pub fn discard_and_close(&mut self, id: DocId) {
        self.ui(Command::CloseDocument {
            document_id: Some(id),
            discard: true,
        });
    }

    /// The tabs with unsaved changes, in tab order.
    pub fn unsaved(&self) -> Vec<DocId> {
        self.session
            .docs
            .iter()
            .filter(|d| d.dirty())
            .map(|d| d.id)
            .collect()
    }

    pub fn quit_plan(&self) -> QuitPlan {
        match self.unsaved().as_slice() {
            [] => QuitPlan::Close,
            [one] => QuitPlan::ConfirmOne(*one),
            many => QuitPlan::ConfirmMany(many.len()),
        }
    }

    /// Whether an export chosen before quitting finished; clears the flag.
    pub fn take_quit_request(&mut self) -> bool {
        std::mem::take(&mut self.quit_requested)
    }

    /// What the save dialog shows for `doc` (spec 05 §7.6): the panel's format, and the
    /// title (derived documents) or the source name with "_edit".
    pub fn save_request(&self, doc: DocId, then: AfterExport) -> Option<SaveRequest> {
        let d = self.session.doc(doc)?;
        let s = self.panel.export;
        let stem = match (&d.source_path, d.derived) {
            (Some(p), false) => format!(
                "{}_edit",
                p.file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ),
            _ => d.title.clone(),
        };
        Some(SaveRequest {
            doc,
            file_name: format!("{}.{}", sanitize_file_name(&stem), s.format.extension()),
            folder: d
                .source_path
                .as_deref()
                .and_then(Path::parent)
                .map(|p| p.display().to_string()),
            format: s.format,
            quality: s.quality,
            then,
        })
    }

    /// The save dialog returned `path` with file type `format`. The dialog asked about
    /// overwriting already, so `overwrite = true` (spec 05 §7.6).
    pub fn export_to(&mut self, req: &SaveRequest, path: String, format: ExportFormat) {
        let cmd = Command::Export {
            document_id: Some(req.doc),
            path,
            format: Some(format.as_str().to_string()),
            quality: req.quality,
            bit_depth: Default::default(),
            overwrite: true,
            background: "#ffffff".into(),
        };
        self.dispatch_then(Request::new(cmd, Origin::Ui), req.then);
    }

    /// `Ctrl+E` and the panel button: next to the source file, or the save dialog for a
    /// document without one (spec 01 §9.1 `export_quick`).
    pub fn quick_export(&mut self) -> Option<Effect> {
        let id = self.session.active?;
        let d = self.session.doc(id)?;
        if d.source_path.is_none() {
            return self
                .save_request(id, AfterExport::Nothing)
                .map(Effect::SaveDialog);
        }
        let s = self.panel.export;
        self.ui(Command::ExportQuick {
            document_id: Some(id),
            format: s.format.as_str().to_string(),
            quality: s.quality,
        });
        None
    }

    pub(super) fn after_export(&mut self, after: AfterExport, doc: Option<DocId>) {
        match after {
            AfterExport::Nothing => {}
            AfterExport::CloseTab => {
                if let Some(id) = doc {
                    self.ui(Command::CloseDocument {
                        document_id: Some(id),
                        discard: false,
                    });
                }
            }
            AfterExport::Quit => self.quit_requested = true,
        }
    }

    /// `D` and the menu's "検出枠を表示" (spec 05 §7.5, §7.9). Toggles the regions; when the
    /// active document has no detection results, detects them first (like MCP `detect_regions`
    /// with its defaults, without extracting) and the finished job shows them.
    pub(super) fn toggle_regions(&mut self) {
        let Some(id) = self.session.active else {
            self.ui(Command::SetShowRegions { on: None });
            return;
        };
        if self.session.valid_detection(id).is_some_and(|r| !r.is_empty()) {
            self.ui(Command::SetShowRegions { on: None });
        } else if !self.detecting(id) {
            self.ui(Command::detect_regions(None));
        }
    }

    fn submit_image_task(&mut self, kind: ImageTaskKind, work: crate::jobs::ImageWork) {
        let id = self.next_job;
        self.next_job += 1;
        self.image_tasks.insert(id, kind);
        self.runner.submit_image(ImageTask {
            id,
            work,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        self.redraw = true;
    }

    /// `Ctrl+C`: renders the edit result at `Final` quality on a worker (spec 05 §7.6).
    pub fn copy(&mut self) {
        let Some(d) = self.session.active.and_then(|id| self.session.doc(id)) else {
            return;
        };
        let pixels = d.state.canvas_width() as u64 * d.state.canvas_height() as u64;
        if pixels > MAX_COPY_PIXELS {
            self.show_toast(
                format!(
                    "画像が大きすぎてコピーできません({pixels} 画素。1 億画素まで)。書き出しを使ってください"
                ),
                true,
            );
            return;
        }
        let state = d.state.clone();
        let dpi = d.meta.dpi;
        self.submit_image_task(
            ImageTaskKind::Copy { dpi },
            Box::new(move |cancel| {
                let req = RenderRequest::full(&state, Quality::Final, OutFormat::Rgba8);
                render(&state, &req, cancel).map(Arc::new)
            }),
        );
    }

    /// The clipboard as read by the window, pasted as a new tab or a layer of the active tab.
    pub fn paste(&mut self, data: ClipboardData, as_layer: bool) {
        let target = if as_layer { self.session.active } else { None };
        match data {
            ClipboardData::Empty => self.show_toast("クリップボードに画像がありません".into(), true),
            ClipboardData::Files(files) => {
                for path in files {
                    let path = path.display().to_string();
                    let cmd = match target {
                        Some(doc) => Command::AddLayer {
                            document_id: Some(doc),
                            kind: pettan_core::command::NewLayerKind::Image,
                            path: Some(path),
                            name: None,
                            index: None,
                        },
                        None => Command::OpenImage { path },
                    };
                    self.ui(cmd);
                }
            }
            ClipboardData::Dib(bytes) => {
                let kind = match target {
                    Some(doc) => ImageTaskKind::PasteAsLayer { doc },
                    None => ImageTaskKind::PasteAsTab {
                        dpi: clipboard::dib_dpi(&bytes),
                    },
                };
                self.submit_image_task(
                    kind,
                    Box::new(move |_| {
                        let p = clipboard::dib_to_image(&bytes)?;
                        // Mips are built here, off the UI thread (spec 01 §9.6).
                        p.image.ensure_mips();
                        Ok(Arc::new(p.image))
                    }),
                );
            }
        }
    }

    /// A copy or paste task finished on a worker (`WM_APP_JOB_DONE`).
    pub fn finish_image(&mut self, done: ImageDone) {
        let Some(kind) = self.image_tasks.remove(&done.id) else {
            return;
        };
        self.redraw = true;
        let image: Arc<Image> = match done.result {
            Ok(i) => i,
            Err(e) => {
                if e.code != ErrorCode::Cancelled {
                    self.show_toast(e.message, true);
                }
                return;
            }
        };
        let cmd = match kind {
            ImageTaskKind::Copy { dpi } => {
                self.clipboard_out = Some((image, dpi));
                return;
            }
            ImageTaskKind::PasteAsTab { dpi } => Command::NewDocumentFromImage { image, dpi },
            ImageTaskKind::PasteAsLayer { doc } => Command::AddLayerFromImage {
                document_id: Some(doc),
                image,
                name: PASTED_LAYER_NAME.to_string(),
            },
        };
        self.ui(cmd);
    }

    /// A finished copy for the window to put on the clipboard (`CF_DIBV5` bytes).
    pub fn take_clipboard(&mut self) -> Option<Result<Vec<u8>, Error>> {
        let (image, dpi) = self.clipboard_out.take()?;
        Some(clipboard::image_to_dibv5(&image, dpi))
    }
}

/// Replaces characters Windows does not allow in file names.
pub fn sanitize_file_name(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let t = t.trim().trim_end_matches('.').to_string();
    if t.is_empty() {
        "無題".to_string()
    } else {
        t
    }
}

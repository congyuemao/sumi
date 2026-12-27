//! Crash recovery and the history kept on disk (`sumi_format::history`):
//! every change is journalled as it is made; sessions that did not end
//! normally are offered for recovery at start-up, and 文件 → 恢复文件 lists
//! every kept session. Opening a `.sai2` file that sumi saved brings its
//! undo history back.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui;
use sumi_core::{Document, Editor};
use sumi_format::history::{self, Entry, Replay, Session, SessionInfo, retention};

use super::{App, Pending};
use crate::i18n::{tr, trc, trf};

/// Up to this many journal lines are replayed when a file's history is
/// brought back on opening it (larger histories would make opening slow).
const MAX_REOPEN_REPLAY: usize = 3000;

/// The 恢复文件 window.
pub struct RecoverDialog {
    pub sessions: Vec<SessionInfo>,
    pub selected: Option<usize>,
    /// Replay from the start, bringing the whole undo history back.
    pub full_history: bool,
    /// Opened at start-up because something crashed.
    pub startup: bool,
    page: RecoveryPage,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecoveryPage {
    List,
    Details,
    ConfirmDelete,
}

/// Where sessions are kept: the self-test uses its own folder.
pub fn history_root() -> PathBuf {
    if std::env::var_os("SUMI_HISTORY_DIR").is_none()
        && let Some(dir) = std::env::var_os("SUMI_SELFTEST")
    {
        return PathBuf::from(dir).join("history");
    }
    history::default_root()
}

/// Bytes of undo history kept in memory before older steps move to disk:
/// `SUMI_HISTORY_MEMORY_MB`, 1 MB in the self-test (so it is exercised),
/// else the configured budget (1 GiB by default).
fn history_budget(configured: usize) -> usize {
    let mb = std::env::var("SUMI_HISTORY_MEMORY_MB")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(if std::env::var_os("SUMI_SELFTEST").is_some() {
            1
        } else {
            configured.clamp(1, 65536)
        });
    mb.saturating_mul(1 << 20)
}

fn age(ms: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    let s = now.saturating_sub(ms) / 1000;
    match s {
        0..60 => tr("刚刚").into(),
        60..3600 => trf("{n} 分钟前", &[("n", &(s / 60))]),
        3600..86400 => trf("{n} 小时前", &[("n", &(s / 3600))]),
        _ => trf("{n} 天前", &[("n", &(s / 86400))]),
    }
}

fn timestamp(ms: u64) -> String {
    if ms == 0 {
        return tr("未知").into();
    }
    #[cfg(windows)]
    if let Some(seconds) = local_seconds(ms) {
        return format_timestamp(seconds, tr("本地时间"));
    }
    format_timestamp((ms / 1000) as i64, "UTC")
}

#[cfg(windows)]
fn local_seconds(ms: u64) -> Option<i64> {
    use windows_sys::Win32::{Foundation::FILETIME, Storage::FileSystem::FileTimeToLocalFileTime};
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    const TICKS_PER_SECOND: u64 = 10_000_000;
    let ticks = ms.checked_mul(10_000)?.checked_add(UNIX_EPOCH_TICKS)?;
    let utc = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut local = FILETIME::default();
    // SAFETY: the two FILETIME values are distinct and live for this call.
    if unsafe { FileTimeToLocalFileTime(&utc, &mut local) } == 0 {
        return None;
    }
    let ticks = (u64::from(local.dwHighDateTime) << 32) | u64::from(local.dwLowDateTime);
    Some((ticks / TICKS_PER_SECOND) as i64 - (UNIX_EPOCH_TICKS / TICKS_PER_SECOND) as i64)
}

/// Convert Unix days to a Gregorian date using March-based 400-year eras.
fn format_timestamp(seconds: i64, zone: &str) -> String {
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let march_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * march_month + 2) / 5 + 1;
    let month = (march_month + 2) % 12 + 1;
    let year = era * 400 + year_of_era + i64::from(month <= 2);
    let time = seconds.rem_euclid(86_400);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} {zone}",
        time / 3600,
        time / 60 % 60,
        time % 60,
    )
}

fn session_name(info: &SessionInfo) -> std::borrow::Cow<'_, str> {
    info.file
        .as_deref()
        .and_then(Path::file_name)
        .map_or(tr("未命名画布").into(), |name| name.to_string_lossy())
}

/// SAI's status column (RcvStat_*).
fn session_state(info: &SessionInfo) -> &'static str {
    match info.status {
        history::Status::Unsaved => tr("未保存"),
        history::Status::Saved => tr("已保存"),
        history::Status::Unlinked => tr("保存位置无效"),
        history::Status::Working => tr("工作中"),
        history::Status::Crashed => tr("强制退出"),
    }
}

/// SAI's protection column (RcvProt_*): which part cleanup may delete.
fn session_protection(info: &SessionInfo) -> &'static str {
    match info.protection() {
        history::Protection::None => tr("删除目标"),
        history::Protection::Part => tr("部分锁定"),
        history::Protection::All => trc("恢复记录保护", "锁定"),
    }
}

impl RecoverDialog {
    pub(crate) fn details(&self) -> Option<String> {
        if self.page != RecoveryPage::Details {
            return None;
        }
        let info = self.sessions.get(self.selected?)?;
        let file = info
            .file
            .as_ref()
            .map_or(tr("未保存").into(), |p| p.to_string_lossy());
        let mut details = trf(
            "画布：{name}\n创建日期：{created}\n修改日期：{updated}\n原文件路径：{file}\n恢复目录：{dir}\n记录条数：{entries}",
            &[
                ("name", &session_name(info)),
                ("created", &timestamp(info.created)),
                ("updated", &timestamp(info.updated)),
                ("file", &file),
                ("dir", &info.dir.display()),
                ("entries", &info.entries),
            ],
        );
        if let Some(n) = info.link.saved_line {
            details.push('\n');
            details.push_str(&trf("关联 SAI2 文件的记录：前 {n} 条", &[("n", &n)]));
        }
        match info.damaged {
            Some(0) => {
                details.push('\n');
                details.push_str(tr("记录无法读取，只能恢复开始编辑时的画布。"));
            }
            Some(n) => {
                details.push('\n');
                details.push_str(&trf(
                    "记录从第 {n} 条起损坏，此后的步骤可能无法恢复。",
                    &[("n", &n)],
                ));
            }
            None => {}
        }
        let state = session_state(info);
        let protection = session_protection(info);
        let args: &[(&str, &dyn std::fmt::Display)] =
            &[("state", &state), ("protection", &protection)];
        details.push('\n');
        details.push_str(&if info.protected {
            trf(
                "状态：{state}　保护：{protection}（已保护，跳过自动清理）",
                args,
            )
        } else {
            trf("状态：{state}　保护：{protection}", args)
        });
        Some(details)
    }

    /// The window without the session that was just recovered; `None` when
    /// it has nothing more to offer. After a crash with several pictures
    /// open the next start offers none of them again, so the window has to
    /// stay until the user has dealt with all of them.
    fn after_recovering(mut self, dir: &Path) -> Option<Self> {
        self.sessions.retain(|s| s.dir != dir);
        if !self.startup || self.sessions.is_empty() {
            return None;
        }
        self.selected = Some(0);
        self.full_history = false;
        Some(self)
    }

    fn show_page(
        &mut self,
        ctx: &egui::Context,
        m: &crate::ui::theme::Metrics,
    ) -> sumi_format::Result<()> {
        use crate::ui::dialog::{self, Answer};
        let Some(i) = self.selected.filter(|&i| i < self.sessions.len()) else {
            self.page = RecoveryPage::List;
            return Ok(());
        };
        let info = &self.sessions[i];
        let confirm = self.page == RecoveryPage::ConfirmDelete;
        let (id, title, size, body) = if confirm {
            (
                "sumi-recover-confirm",
                tr("确认删除恢复数据"),
                egui::vec2(460.0, 210.0),
                trf(
                    "删除“{name}”的恢复数据？\n恢复目录：{dir}",
                    &[("name", &session_name(info)), ("dir", &info.dir.display())],
                ),
            )
        } else {
            (
                "sumi-recover-details",
                tr("恢复记录详情"),
                egui::vec2(520.0, 310.0),
                self.details().unwrap_or_default(),
            )
        };
        let answer = dialog::show(ctx, id, title, size, true, m, |ui, c| {
            let mut area = c.shrink(10.0 * m.scale);
            area.max.y = c.max.y - 38.0 * m.scale;
            ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&body)
                                .size(m.font)
                                .color(crate::ui::theme::TEXT),
                        )
                        .wrap(),
                    );
                });
            });
            if confirm {
                match dialog::footer(ui, c, m, &[(tr("删除"), true), (tr("取消"), true)]) {
                    Some(0) => Some(Answer::Ok),
                    Some(_) => Some(Answer::Cancel),
                    None => None,
                }
            } else {
                dialog::footer(ui, c, m, &[(tr("返回"), true)]).map(|_| Answer::Cancel)
            }
        });
        if let Some(answer) = answer {
            self.page = RecoveryPage::List;
            if confirm && answer == Answer::Ok {
                history::delete(info)?;
                self.sessions.remove(i);
                self.selected = self.sessions.len().checked_sub(1).map(|last| i.min(last));
            }
        }
        Ok(())
    }
}

/// Worth offering: it has changes, or its journal is damaged (the user
/// should see it and may want what can be read, or to delete it).
fn recoverable(info: &SessionInfo) -> bool {
    info.entries > 0 || info.damaged.is_some()
}

/// One line of the recovery list.
fn session_row(sess: &SessionInfo) -> String {
    let mut row = trf(
        "{name}　{age}　{steps} 步　{state}　{protection}",
        &[
            ("name", &session_name(sess)),
            ("age", &age(sess.updated)),
            ("steps", &sess.entries),
            ("state", &session_state(sess)),
            ("protection", &session_protection(sess)),
        ],
    );
    if sess.damaged.is_some() {
        row.push('　');
        row.push_str(tr("记录损坏"));
    }
    row
}

/// The recovery session a document was replayed from, for recording to go on
/// in it.
pub(super) struct Replayed {
    dir: PathBuf,
    /// What the journal was before the replay; `None` when it must not be
    /// continued because the document does not hold all of it.
    stamp: Option<history::Stamp>,
}

impl Replayed {
    /// Call this before replaying `dir`. Nobody holds the session's lock while
    /// it is replayed, so another sumi can continue it in that time. Recording
    /// on after lines this document never saw would mix two pictures; the
    /// stamp shows it.
    fn before(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            stamp: history::Stamp::of(dir).ok(),
        }
    }
}

impl App {
    pub(super) fn report_spill_warning(&mut self) {
        if let Some(error) = self.doc.editor.take_spill_warning() {
            self.spill_warning(&error);
        }
    }

    fn spill_warning(&mut self, error: &str) {
        self.status = trf(
            "⚠ 撤销历史写盘失败，已保留在内存中：{error}",
            &[("error", &error)],
        );
        eprintln!("{}", self.status);
    }

    pub(super) fn close_session(&mut self) {
        if let Some(error) = self.doc.close_session() {
            self.spill_warning(&error);
        }
    }

    /// [`Self::close_session`] for a parked document.
    pub(super) fn close_parked_session(&mut self, document: usize) {
        let error = self.docs[document].as_mut().and_then(|d| d.close_session());
        if let Some(error) = error {
            self.spill_warning(&error);
        }
    }

    /// Start-up: drop old sessions, start recording, and offer what a crash
    /// left behind.
    pub(super) fn start_history(&mut self) {
        let removed = history::prune_all(
            &self.history_root,
            retention(self.ui_cfg.history_days),
            retention(self.ui_cfg.unsaved_history_days),
        );
        if removed > 0 {
            self.status = trf(
                "已清理 {removed} 个过期的恢复记录",
                &[("removed", &removed)],
            );
        }
        let since = history::swap_run_marker(&self.history_root);
        self.start_session(None);
        // Like SAI, only crashes since the previous start are offered here;
        // older ones stay in 恢复文件 (crashed sessions are never cleaned up).
        let crashed: Vec<SessionInfo> = history::crashed_since(&self.history_root, since)
            .into_iter()
            .filter(recoverable)
            .collect();
        if !crashed.is_empty() && self.selftest.is_none() {
            self.recover = Some(RecoverDialog {
                selected: Some(0),
                sessions: crashed,
                full_history: false,
                startup: true,
                page: RecoveryPage::List,
            });
        }
    }

    /// Begin a new journal for the current document (or go on with the one it
    /// was replayed from).
    pub(super) fn start_session(&mut self, resume: Option<&Replayed>) {
        self.close_session();
        self.doc
            .editor
            .set_history_limit(self.ui_cfg.history_steps.clamp(1, 100000));
        self.doc.session_record = self.ui_cfg.keep_history
            && (self.doc.file.is_some() || self.ui_cfg.keep_unsaved_history);
        let resume = resume.filter(|_| self.doc.session_record);
        self.doc.record_problem = None;
        let fresh = |app: &Self| {
            Session::start(
                &app.history_root,
                app.doc.editor.document(),
                app.doc.file.as_deref(),
            )
        };
        let continued = |replayed: &Replayed| match &replayed.stamp {
            Some(stamp) => Session::resume_unchanged(&replayed.dir, stamp),
            None => Err(sumi_format::Error::Unsupported(
                "not all of the journal could be replayed".into(),
            )),
        };
        let started = match resume {
            Some(replayed) => continued(replayed).or_else(|e| {
                // A damaged journal is never continued (its lines after the
                // damage are the only copy), nor one that another sumi went on
                // with meanwhile: record the recovered canvas anew. `retire`
                // leaves a session alone that somebody is using.
                let dir = &replayed.dir;
                eprintln!(
                    "recording anew instead of continuing {}: {e}",
                    dir.display()
                );
                let started = fresh(self);
                if started.is_ok() {
                    let _ = history::retire(dir);
                }
                started
            }),
            None => fresh(self),
        };
        match started {
            Ok(mut s) => {
                // undo history beyond the budget waits in the session folder
                if self.ui_cfg.history_spill
                    && let Ok(f) = s.spill_file()
                {
                    self.doc
                        .editor
                        .set_spill(Box::new(f), history_budget(self.ui_cfg.history_memory_mb));
                }
                // Without recovery, retain only the temporary spill store.
                // No snapshot means this session can never be offered for recovery.
                if !self.doc.session_record {
                    s.wait();
                    let _ = std::fs::remove_file(s.dir().join("base.snap"));
                }
                self.doc.session = Some(s);
            }
            Err(e) => {
                self.doc.session = None;
                self.not_recorded(trf(
                    "⚠ 无法记录恢复信息：{error}",
                    &[("error", &crate::i18n::error_text(&e))],
                ));
            }
        }
    }

    /// The folder of the session being recorded (self-test).
    pub(crate) fn session_dir(&self) -> Option<PathBuf> {
        self.doc.session.as_ref().map(|s| s.dir().to_path_buf())
    }

    /// The document is not recorded: say so now, and again with the messages
    /// that would hide it ([`Self::opened`]).
    fn not_recorded(&mut self, problem: String) {
        eprintln!("{problem}");
        self.status.clone_from(&problem);
        self.doc.record_problem = Some(problem);
    }

    /// Show `text` about the document just opened, saved or recovered. When
    /// its recording could not start, that is said in the same line: the
    /// next message would otherwise hide the only warning there is.
    pub(super) fn opened(&mut self, text: String) {
        self.status =
            super::join_notes([text, self.doc.record_problem.clone().unwrap_or_default()]);
    }

    /// Note a change in the journal.
    pub(super) fn journal(&mut self, e: Entry) {
        if let Some(warning) = self.doc.journal(e) {
            self.status = warning;
        }
    }

    /// The document was saved to `path`, its file from now on.
    pub(super) fn journal_saved(&mut self, path: &Path) {
        if !self.ui_cfg.keep_history {
            return;
        }
        // A canvas without a file may not have been recorded (keeping
        // unsaved canvases can be turned off), and recording may have
        // stopped with an error. The saved file is a new chance and, with
        // the document on screen as the base, a clean beginning.
        if !self.doc.session_record || self.doc.session.is_none() {
            self.start_session(None);
        }
        if let Some(s) = self.doc.session.as_mut()
            && let Err(e) = s.saved(path)
        {
            // Without the save in the journal, cleanup would take the
            // session for unsaved work. Like any journal error, stop it.
            self.doc.session = None;
            self.not_recorded(trf(
                "⚠ 写入恢复记录失败：{error}",
                &[("error", &crate::i18n::error_text(&e))],
            ));
        }
    }

    /// Warn when the base snapshot of the session could not be written:
    /// the session can then never be recovered, so it ends here and the next
    /// save tries again. (Its journal would grow in a folder that no list of
    /// recoverable sessions shows.)
    fn report_session_write_error(&mut self) {
        let Some(e) = self
            .doc
            .session
            .as_mut()
            .and_then(Session::take_write_error)
        else {
            return;
        };
        if self.doc.session_record {
            if let Some(session) = self.doc.session.take() {
                session.close();
            }
            self.not_recorded(trf(
                "⚠ 写入恢复记录失败：{error}",
                &[("error", &crate::i18n::error_text(&e))],
            ));
        }
    }

    /// Write a checkpoint now and then (in the background), so recovery
    /// need not replay the whole session.
    pub(super) fn maybe_checkpoint(&mut self) {
        self.report_session_write_error();
        // A text session is one merged undo step. A checkpoint in the middle
        // of it would split that step for recovery: undoing (Esc, Ctrl+Z)
        // would then only take back the part recorded after the checkpoint.
        if self.busy() || self.text_edit.is_some() || !self.doc.session_record {
            return;
        }
        if let Some(s) = self.doc.session.as_mut()
            && s.checkpoint_due()
        {
            s.checkpoint(self.doc.editor.document());
        }
    }

    /// Make `ed` the document and history (a new, opened or recovered
    /// document), recording it from here on.
    pub(super) fn install(&mut self, ed: Editor, file: Option<PathBuf>, resume: Option<&Replayed>) {
        self.push_doc(ed);
        self.doc.file = file;
        self.start_session(resume);
    }

    /// Open a `.sai2` file; when sumi saved it and its session is still
    /// kept, replay that session up to the save so the undo history comes
    /// back (SAI 2's "打开 SAI2 文件时恢复历史记录").
    pub(super) fn open_with_history(&mut self, path: &Path, doc: Document) -> Option<usize> {
        if self.ui_cfg.reopen_history
            && let Some((info, n, mode)) = history::find_saved_for_reopen(&self.history_root, path)
            && n <= MAX_REOPEN_REPLAY
            && let replayed = Replayed::before(&info.dir)
            && let Ok(ed) = history::replay(&info.dir, mode)
            // Old writers numbered the file independently of its journal.
            // Only attach history whose layer handles match the actual file.
            && ed.document().walk().iter().map(|l| l.id).eq(doc.walk().iter().map(|l| l.id))
            // The replayed document replaces the one read from the file, so it
            // must be the same drawing, not only have the same layers.
            && sumi_format::saves_as(ed.document(), path, &doc)
        {
            let steps = ed.undo_label().map_or(0, |_| n);
            let resume = (mode == Replay::Full).then_some(&replayed);
            self.install(ed, Some(path.to_path_buf()), resume);
            return Some(steps);
        }
        self.install(Editor::new(doc), Some(path.to_path_buf()), None);
        None
    }

    pub fn open_recover_dialog(&mut self) {
        let sessions: Vec<SessionInfo> = history::list(&self.history_root)
            .into_iter()
            .filter(|s| !s.alive && recoverable(s))
            .collect();
        self.recover = Some(RecoverDialog {
            selected: (!sessions.is_empty()).then_some(0),
            sessions,
            full_history: false,
            startup: false,
            page: RecoveryPage::List,
        });
    }

    /// Replay a kept session and make it the document (unsaved).
    pub(super) fn recover_now(&mut self, dir: PathBuf, full: bool) {
        let how = if full { Replay::Full } else { Replay::Fast };
        let info = history::session_info(&self.history_root, &dir);
        let damaged = info.as_ref().is_some_and(|s| s.damaged.is_some());
        let mut file = info
            .and_then(|s| s.file)
            // Records made before 1.2.0 can name an imported PSD here.
            .filter(|file| !super::documents::exchange_format(file));
        let mut replayed = Replayed::before(&dir);
        let mut missing = None;
        let result = if damaged {
            Err(None)
        } else {
            history::replay(&dir, how).map_err(Some)
        };
        // When the end of the journal cannot be reached, the furthest state
        // that can be is worth far more to the user than the error.
        let result = result.or_else(|error| match history::recover(&dir, |_| {}) {
            Ok(r) => {
                replayed.stamp = None;
                missing = r.stopped;
                Ok(r.editor)
            }
            Err(e) => Err(error.unwrap_or(e)),
        });
        match result {
            Ok(ed) => {
                // A file that another tab has open stays that tab's: two tabs
                // saving to one file would overwrite each other. Saving the
                // recovered canvas then asks for a name.
                let taken = file.take_if(|p| self.tab_for_path(p).is_some());
                self.install(ed, file, Some(&replayed));
                if let Some(path) = taken {
                    self.doc.doc_title = path.file_stem().map(|s| s.to_string_lossy().into_owned());
                }
                // a recovered document is not saved anywhere yet
                self.doc.saved_state = super::docs::NEVER_SAVED;
                self.opened(match missing {
                    None => tr("已恢复。请尽快保存。").into(),
                    Some(error) => trf(
                        "⚠ 已恢复到能够读取的最后一步，之后的步骤无法恢复：{error}。请尽快保存。",
                        &[("error", &crate::i18n::error_text(&error))],
                    ),
                });
            }
            Err(e) => {
                self.status = trf(
                    "⚠ 恢复失败：{error}",
                    &[("error", &crate::i18n::error_text(&e))],
                )
            }
        }
    }

    /// The 恢复文件 window.
    pub fn recover_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = self.recover.as_mut() else {
            return;
        };
        if d.page != RecoveryPage::List {
            if let Err(error) = d.show_page(ctx, &self.metrics) {
                self.status = trf(
                    "⚠ 无法删除恢复记录：{error}",
                    &[("error", &crate::i18n::error_text(&error))],
                );
            }
            return;
        }
        let mut recover = false;
        let mut close = false;
        let m = self.metrics;
        let q = |v: f32| (v * m.scale).round();
        let title = if d.startup {
            tr("上次没有正常退出")
        } else {
            tr("恢复文件")
        };
        let intro = if d.startup {
            tr("以下画布未正常关闭，可恢复到最后一次修改：")
        } else {
            tr("最近的编辑记录（包括崩溃及关闭时未保存的画布）：")
        };
        let lines: Vec<String> = d.sessions.iter().map(session_row).collect();
        // SAI-like 520 px, wider when a longer language needs it (with a
        // letter's room to the border), never wider than the screen
        let tw = |t: &str| crate::ui::paint::text_width(ctx, t, m.font) / m.scale;
        let bw = [tr("查看详情"), tr("删除记录")]
            .iter()
            .map(|t| tw(t) + 14.0)
            .fold(80.0, f32::max)
            .ceil();
        let protect = tr("保护记录（跳过自动清理）");
        let width = [
            tw(intro) + 34.0,
            lines.iter().map(|r| tw(r)).fold(0.0, f32::max) + 42.0,
            tw(tr("同时恢复全部撤销历史（从头重放，较慢）")) + 46.0,
            tw(protect) + 2.0 * bw + 68.0,
        ]
        .into_iter()
        .fold(520.0, f32::max)
        .min(ctx.content_rect().width() / m.scale - 16.0)
        .ceil();
        let answer = crate::ui::dialog::show(
            ctx,
            "sumi-recover",
            title,
            egui::vec2(width, 340.0),
            true,
            &m,
            |ui, c| {
                use crate::ui::paint;
                paint::text_at(
                    ui.painter(),
                    c.min.x + q(10.0),
                    c.min.y + q(16.0),
                    intro,
                    m.font,
                    crate::ui::theme::TEXT,
                );
                // the protect label wraps before the two buttons beside it
                // when the window is narrow; the list gives up the room
                let protect_x = c.min.x + q(10.0) + q(15.0) + q(4.0);
                let protect_room = c.max.x - q(20.0 + 2.0 * bw) - q(8.0) - protect_x;
                let one = paint::wrapped_size(ctx, "Ag", m.font, f32::INFINITY, 1).y;
                let protect_h =
                    paint::wrapped_size(ctx, protect, m.font, protect_room, paint::WRAP_LINES).y;
                let extra = (protect_h - one).max(0.0).ceil();
                // the list, like SAI's list boxes: white, 25-px rows, the
                // selected row in the selection colours
                let list = paint::r(
                    c.min.x + q(8.0),
                    c.min.y + q(30.0),
                    c.width() - q(16.0),
                    q(190.0) - extra,
                );
                paint::sai_box(ui.painter(), list, &paint::SUNKEN);
                let row_h = q(25.0);
                if d.sessions.is_empty() {
                    paint::text_at(
                        ui.painter(),
                        list.min.x + q(7.0),
                        list.min.y + row_h / 2.0 + 2.0,
                        tr("没有可恢复的记录。"),
                        m.font,
                        crate::ui::theme::TEXT_DISABLED,
                    );
                }
                let inner = list.shrink(q(3.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
                    ui.set_clip_rect(inner.intersect(ui.clip_rect()));
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show_rows(ui, row_h, d.sessions.len(), |ui, rows| {
                            for i in rows {
                                let row = ui
                                    .allocate_space(egui::vec2(ui.available_width(), row_h))
                                    .1
                                    .shrink2(egui::vec2(0.0, 1.0));
                                if d.selected == Some(i) {
                                    paint::fill(ui.painter(), row, crate::ui::theme::SEL_EDGE);
                                    paint::fill(
                                        ui.painter(),
                                        row.shrink(1.0),
                                        crate::ui::theme::SEL_INNER,
                                    );
                                    paint::fill(
                                        ui.painter(),
                                        row.shrink(2.0),
                                        crate::ui::theme::SEL_FILL,
                                    );
                                }
                                paint::text_at(
                                    ui.painter(),
                                    row.min.x + q(3.0),
                                    row.center().y,
                                    &lines[i],
                                    m.font,
                                    crate::ui::theme::TEXT,
                                );
                                if ui
                                    .interact(
                                        row,
                                        egui::Id::unique(("sumi-recover-row", i)),
                                        egui::Sense::click(),
                                    )
                                    .clicked()
                                {
                                    d.selected = Some(i);
                                }
                            }
                        });
                });
                let (resp, _) = crate::ui::widgets::check_box(
                    ui,
                    egui::pos2(c.min.x + q(10.0), list.max.y + q(8.0)),
                    tr("同时恢复全部撤销历史（从头重放，较慢）"),
                    d.full_history,
                    true,
                    egui::Id::unique("sumi-recover-full"),
                    &m,
                );
                if resp.clicked() {
                    d.full_history = !d.full_history;
                }
                let sel = d.selected.filter(|&i| i < d.sessions.len());
                let y = list.max.y + q(34.0);
                let selected = sel.and_then(|i| d.sessions.get_mut(i));
                let protected = selected.as_ref().is_some_and(|info| info.protected);
                let (toggle, _) = crate::ui::widgets::check_box_lines(
                    ui,
                    egui::pos2(c.min.x + q(10.0), y),
                    protect,
                    protected,
                    selected.is_some(),
                    egui::Id::unique("sumi-recover-protect"),
                    &m,
                    protect_room,
                    paint::WRAP_LINES,
                );
                if toggle.clicked()
                    && let Some(info) = selected
                {
                    match history::set_protected(info, !protected) {
                        Ok(()) => info.protected = !protected,
                        Err(e) => {
                            self.status = trf(
                                "⚠ 无法更改恢复记录保护：{error}",
                                &[("error", &crate::i18n::error_text(&e))],
                            )
                        }
                    }
                }
                if crate::ui::dialog::text_button(
                    ui,
                    paint::r(c.max.x - q(20.0 + 2.0 * bw), y - q(3.0), q(bw), q(21.0)),
                    tr("查看详情"),
                    sel.is_some(),
                    egui::Id::unique("sumi-recover-info"),
                    &m,
                ) {
                    d.page = RecoveryPage::Details;
                }
                if crate::ui::dialog::text_button(
                    ui,
                    paint::r(c.max.x - q(12.0 + bw), y - q(3.0), q(bw), q(21.0)),
                    tr("删除记录"),
                    sel.is_some(),
                    egui::Id::unique("sumi-recover-delete"),
                    &m,
                ) {
                    d.page = RecoveryPage::ConfirmDelete;
                }
                let later = if d.startup {
                    tr("以后再说")
                } else {
                    tr("关闭")
                };
                match crate::ui::dialog::footer(
                    ui,
                    c,
                    &m,
                    &[(tr("恢复"), sel.is_some()), (later, true)],
                ) {
                    Some(0) => recover = true,
                    Some(_) => close = true,
                    None => {}
                }
                None
            },
        );
        if answer == Some(crate::ui::dialog::Answer::Cancel) {
            close = true;
        }
        if close {
            self.recover = None;
            return;
        }
        if recover && let Some(info) = d.selected.and_then(|i| d.sessions.get(i)) {
            let dir = info.dir.clone();
            let pending = Pending::Recover(dir.clone(), d.full_history);
            let dialog = self.recover.take();
            let open = self.doc_count();
            // Not `request`: it refuses while another window is open, and
            // the first-start wizard may be waiting under this one.
            if !self.mcp_running() && !self.busy() {
                self.run_pending(pending);
            }
            self.recover = dialog.and_then(|d| {
                if d.startup && self.doc_count() == open {
                    // it could not be read: the status bar says why
                    return Some(d);
                }
                d.after_recovering(&dir)
            });
        }
    }
}

impl Drop for App {
    /// A normal exit closes the session; a panic leaves it for recovery.
    fn drop(&mut self) {
        if !std::thread::panicking() {
            for index in 0..self.doc_count() {
                self.activate_doc(index);
                self.close_session();
            }
            history::prune_all(
                &self.history_root,
                retention(self.ui_cfg.history_days),
                retention(self.ui_cfg.unsaved_history_days),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dialog(root: &Path, startup: bool) -> RecoverDialog {
        let doc = Document::new(8, 8, None).unwrap();
        for _ in 0..3 {
            let mut session = Session::start(root, &doc, None).unwrap();
            session.record(&Entry::BeginBatch).unwrap();
            session.record(&Entry::EndBatch).unwrap();
            session.close();
        }
        RecoverDialog {
            sessions: history::list(root),
            selected: Some(1),
            full_history: true,
            startup,
            page: RecoveryPage::List,
        }
    }

    /// Several pictures were open when sumi crashed: recovering one must not
    /// take the others off the list.
    #[test]
    fn the_startup_window_keeps_offering_the_other_sessions() {
        let temp = crate::settings_file::tests::TempDir::new("recover-rest");
        let d = dialog(&temp.0.join("a"), true);
        let dirs: Vec<_> = d.sessions.iter().map(|s| s.dir.clone()).collect();
        assert_eq!(dirs.len(), 3);
        let d = d.after_recovering(&dirs[1]).expect("two are left");
        let left: Vec<_> = d.sessions.iter().map(|s| &s.dir).collect();
        assert_eq!(left, [&dirs[0], &dirs[2]]);
        assert_eq!((d.selected, d.full_history), (Some(0), false));
        let d = d.after_recovering(&dirs[0]).expect("one is left");
        assert!(d.after_recovering(&dirs[2]).is_none());
        // the window opened from the menu closes, as before
        let d = dialog(&temp.0.join("b"), false);
        let first = d.sessions[0].dir.clone();
        assert!(d.after_recovering(&first).is_none());
    }
}

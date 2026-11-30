//! Application adapter for CSV/geographic preparation and page navigation.
mod view;
use self::view::{TableRequest, TableView};
use crate::app::reader_jobs::{self, JobClass, Priority};
use gpui_kit::*;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};
use superfile_core::resources::TextSnapshot;
use superfile_services::limits as reader_limits;

#[derive(Clone)]
enum Source {
    Text(Arc<TextSnapshot>),
    File(PathBuf),
    GeoText(Arc<TextSnapshot>),
    GeoFile(PathBuf),
}
pub(super) struct CsvTable {
    suspended: bool,
    source: Option<Source>,
    base_dir: Option<PathBuf>,
    delimiter: u8,
    format: &'static str,
    filter: String,
    row_start: usize,
    column_start: usize,
    previous: Vec<usize>,
    task: Option<Task<()>>,
    view: Entity<TableView>,
    _subscription: Subscription,
}
impl CsvTable {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let view = cx.new(|_| {
            TableView::new(
                super::host(),
                reader_limits::CSV_COLUMNS,
                reader_limits::CSV_CELL_CHARS,
                super::source::show_text_dialog,
            )
        });
        let owner = cx.entity().downgrade();
        view.update(cx, |view, _| {
            view.filter_rows = Some(std::rc::Rc::new(move |window, cx| {
                let Some(table) = owner.upgrade() else {
                    return;
                };
                let current = table.read(cx).filter.clone();
                let owner = owner.clone();
                super::value_edit::dialog(
                    "Filter rows",
                    current,
                    window,
                    cx,
                    move |filter, _, cx| {
                        let table = owner
                            .upgrade()
                            .ok_or_else(|| anyhow::anyhow!("Document closed"))?;
                        table.update(cx, |table, cx| {
                            table.filter = filter.to_owned();
                            table
                                .view
                                .update(cx, |view, _| view.filter = filter.to_owned());
                            table.reload(cx);
                        });
                        Ok(())
                    },
                );
            }))
        });
        let subscription = cx.subscribe(&view, |table, _, request, cx| table.request(*request, cx));
        Self {
            suspended: false,
            source: None,
            base_dir: None,
            delimiter: b',',
            format: "CSV",
            filter: String::new(),
            row_start: 0,
            column_start: 0,
            previous: Vec::new(),
            task: None,
            view,
            _subscription: subscription,
        }
    }
    pub fn bind_editor(
        &self,
        editor: WeakEntity<gpui_kit::component::input::EditorState>,
        cx: &mut Context<Self>,
    ) {
        let owner = cx.entity().downgrade();
        self.view.update(cx, |view, _| {
            view.edit_cell = Some(std::rc::Rc::new(
                move |origin, column, value, window, cx| {
                    let (Some(table), Some(source)) = (owner.upgrade(), editor.upgrade()) else {
                        return false;
                    };
                    if !source.read(cx).context_menu_capabilities().is_editable() {
                        return false;
                    }
                    let Some(Source::Text(snapshot)) = table.read(cx).source.clone() else {
                        return false;
                    };
                    let delimiter = table.read(cx).delimiter;
                    let Some(range) = superfile_services::csv::cell_range(
                        snapshot.as_str(),
                        origin.byte,
                        column,
                        delimiter,
                        value,
                    ) else {
                        return false;
                    };
                    let owner = owner.clone();
                    let editor = editor.clone();
                    let initial = value.to_owned();
                    super::value_edit::dialog(
                        "Edit cell",
                        initial.clone(),
                        window,
                        cx,
                        move |value, window, cx| {
                            if value == initial {
                                return Ok(());
                            }
                            let table = owner
                                .upgrade()
                                .ok_or_else(|| anyhow::anyhow!("Document closed"))?;
                            let encoded = superfile_services::csv::encode_cell(
                                value,
                                &snapshot.as_str()[range.clone()],
                                delimiter,
                            );
                            let updated = super::value_edit::replace(
                                &editor,
                                &snapshot,
                                range.clone(),
                                &encoded,
                                window,
                                cx,
                            )?;
                            table.update(cx, |table, cx| {
                                table.source = Some(Source::Text(updated));
                                if table.filter.is_empty() {
                                    table.view.update(cx, |view, _| view.suspend(true));
                                    table.load_page(cx);
                                } else {
                                    table.reload(cx);
                                }
                            });
                            Ok(())
                        },
                    );
                    true
                },
            ));
        });
    }
    pub fn set_base_dir(&mut self, dir: Option<&Path>) {
        self.base_dir = dir.map(Path::to_path_buf);
    }
    pub fn from_file(
        path: PathBuf,
        format: superfile_services::documents::presentation::TableFormat,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut table = Self::new(cx);
        table.base_dir = path.parent().map(Path::to_path_buf);
        table.delimiter = format.delimiter();
        if let Some(name) = format.geo_name() {
            table.format = name;
            table.source = Some(Source::GeoFile(path));
        } else {
            table.source = Some(Source::File(path));
            table.format = if table.delimiter == b'\t' {
                "TSV"
            } else {
                "CSV"
            };
        }
        table
    }
    pub(super) fn page_detail(&self, cx: &App) -> Option<String> {
        let columns = self.view.read(cx).page.columns;
        (columns > 0).then(|| super::statistics::count_label("Columns in preview", columns))
    }
    pub fn input_snapshot(&self) -> Option<&Arc<TextSnapshot>> {
        match &self.source {
            Some(Source::Text(text) | Source::GeoText(text)) => Some(text),
            _ => None,
        }
    }
    pub fn load(&mut self, text: Arc<TextSnapshot>, delimiter: u8, cx: &mut Context<Self>) {
        if matches!(&self.source, Some(Source::Text(old)) if Arc::ptr_eq(old, &text) || old.as_str() == text.as_str())
        {
            self.resume(cx);
            return;
        }
        self.source = Some(Source::Text(text));
        self.delimiter = delimiter;
        self.format = if delimiter == b'\t' { "TSV" } else { "CSV" };
        self.reload(cx);
    }
    pub fn load_geo(
        &mut self,
        text: Arc<TextSnapshot>,
        format: &'static str,
        cx: &mut Context<Self>,
    ) {
        if matches!(&self.source, Some(Source::GeoText(old)) if Arc::ptr_eq(old, &text) || old.as_str() == text.as_str())
        {
            self.resume(cx);
            return;
        }
        self.source = Some(Source::GeoText(text));
        self.format = format;
        self.reload(cx);
    }
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.view.update(cx, |view, _| view.reset_position());
        self.row_start = 0;
        self.column_start = 0;
        self.previous.clear();
        self.load_page(cx);
    }
    pub fn suspend(&mut self, cx: &mut App) {
        self.view.update(cx, |view, cx| {
            view.clear_images(cx);
            view.suspend(!self.suspended);
            cx.notify();
        });
        self.suspended = true;
        self.task = None;
    }
    fn request(&mut self, request: TableRequest, cx: &mut Context<Self>) {
        if self.suspended || self.task.is_some() {
            return;
        }
        let page = &self.view.read(cx).page;
        match request {
            TableRequest::Retry => {}
            TableRequest::PreviousRows => {
                let Some(start) = self.previous.pop() else {
                    return;
                };
                self.row_start = start;
            }
            TableRequest::NextRows => {
                if !page.more || page.rows.is_empty() {
                    return;
                }
                self.previous.push(self.row_start);
                self.row_start += page.rows.len();
            }
            TableRequest::PreviousColumns => {
                if self.column_start == 0 {
                    return;
                }
                self.column_start = self.column_start.saturating_sub(reader_limits::CSV_COLUMNS);
            }
            TableRequest::NextColumns => {
                if self.column_start + reader_limits::CSV_COLUMNS >= page.columns {
                    return;
                }
                self.column_start += reader_limits::CSV_COLUMNS;
            }
        }
        self.load_page(cx);
    }
    pub fn resume(&mut self, cx: &mut Context<Self>) {
        if self.suspended {
            self.load_page(cx);
        }
    }
    fn load_page(&mut self, cx: &mut Context<Self>) {
        self.suspended = false;
        superfile_services::telemetry::track(
            "csv_page_requested",
            [
                (
                    "row_offset",
                    superfile_services::telemetry::number(self.row_start as u64),
                ),
                (
                    "column_offset",
                    superfile_services::telemetry::number(self.column_start as u64),
                ),
                (
                    "format",
                    superfile_services::telemetry::text(match self.format {
                        "CSV" => "csv",
                        "TSV" => "tsv",
                        "GeoJSON" => "geojson",
                        _ => "table",
                    }),
                ),
            ],
        );
        let Some(source) = self.source.clone() else {
            return;
        };
        self.task = None;
        self.view.update(cx, |view, cx| {
            view.clear_images(cx);
            view.begin(
                self.format,
                self.row_start,
                self.column_start,
                !self.previous.is_empty(),
            );
            cx.notify();
        });
        let (delimiter, row, column) = (self.delimiter, self.row_start, self.column_start);
        let base_dir = self.base_dir.clone();
        let filter = self.filter.clone();
        let (cancel, guard) = superfile_services::work::Cancellation::task();
        let telemetry_started = std::time::Instant::now();
        let work = reader_jobs::run(
            cx.background_executor().clone(),
            JobClass::Projection,
            Priority::Interactive,
            cancel,
            move |cancel| {
                let is_geo = matches!(source, Source::GeoText(_) | Source::GeoFile(_));
                let (page, origins) = match source {
                    Source::GeoText(text) => {
                        superfile_services::geo::read_page(text.as_str().as_bytes(), row, cancel)
                            .map(|page| (page, Vec::new()))
                    }
                    Source::GeoFile(path) => {
                        superfile_services::geo::read_page(std::fs::File::open(path)?, row, cancel)
                            .map(|page| (page, Vec::new()))
                    }
                    Source::Text(text) => superfile_services::csv::read_filtered_page(
                        text.as_str().as_bytes(),
                        delimiter,
                        row,
                        column,
                        &filter,
                        cancel,
                    ),
                    Source::File(path) => superfile_services::csv::read_filtered_page(
                        std::fs::File::open(path)?,
                        delimiter,
                        row,
                        column,
                        &filter,
                        cancel,
                    ),
                }?;
                let images = if is_geo {
                    HashMap::new()
                } else {
                    resolve_page_images(&page, base_dir.as_deref(), cancel)?
                };
                Ok((page, images, origins))
            },
        );
        self.task = Some(cx.spawn(async move |view, cx| {
            let _guard = guard;
            let result = work.await;
            superfile_services::telemetry::result("csv_load", None, telemetry_started, &result);
            let _ = view.update(cx, |view, cx| {
                view.task = None;
                view.view.update(cx, |table, cx| {
                    match result {
                        Ok((page, images, origins)) => {
                            table.origins = origins;
                            table.publish(page, images);
                        }
                        Err(error) => {
                            table.fail(format!("Cannot show {} table: {error:#}", view.format))
                        }
                    }
                    cx.notify();
                });
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn resolve_page_images(
    page: &superfile_core::table::TablePage,
    base_dir: Option<&Path>,
    cancel: &superfile_services::work::Cancellation,
) -> anyhow::Result<HashMap<String, url::Url>> {
    let mut resolved = HashMap::new();
    let mut seen = std::collections::HashSet::new();
    for row in page.rows.iter() {
        for cell in row.iter() {
            cancel.check()?;
            if cell.is_empty() || !seen.insert(cell.as_str()) {
                continue;
            }
            if let Some(url) =
                superfile_services::inline_images::resolve_cell_image_url(cell, base_dir)
            {
                resolved.insert(cell.clone(), url);
            }
        }
    }
    Ok(resolved)
}
impl Render for CsvTable {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.view.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{CsvTable, TextSnapshot};
    use gpui_kit::{AppContext, TestAppContext};
    use std::sync::Arc;
    use superfile_core::resources::ResourcePool;

    #[gpui_kit::test]
    fn replacement_and_cancelled_resume_cannot_publish_an_obsolete_page(cx: &mut TestAppContext) {
        let pool = ResourcePool::with_budgets(0, 16 * 1024);
        let snapshot =
            |text: &str| Arc::new(TextSnapshot::from_chunks(std::iter::once(text), &pool).unwrap());
        let first = snapshot("obsolete,value\nold,old\n");
        let current = snapshot(include_str!(
            "../../../../../assets/reader-contracts/table.csv"
        ));
        let table = cx.update(|cx| cx.new(CsvTable::new));
        cx.update(|cx| {
            table.update(cx, |table, cx| {
                table.load(first, b',', cx);
                table.load(current, b',', cx);
                table.suspend(cx);
                table.suspend(cx);
                table.resume(cx);
                table.suspend(cx);
                table.resume(cx);
            })
        });
        cx.run_until_parked();
        cx.update(|cx| {
            let adapter = table.read(cx);
            assert!(adapter.task.is_none());
            assert!(!adapter.suspended);
            let page = &adapter.view.read(cx).page;
            assert_eq!(page.rows[1], ["中文", "a,b", "line 1\nline 2 \"yes\""]);
            assert_eq!(page.rows.len(), 4);
            let input = adapter.source.clone();
            drop(table);
            assert!(pool.snapshot().working_bytes > 0);
            drop(input);
        });
        cx.run_until_parked();
        assert_eq!(pool.snapshot().working_bytes, 0);
    }
}

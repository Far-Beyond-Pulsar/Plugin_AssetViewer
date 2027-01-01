//! The open texture's channel tools: which channels show, splitting into one
//! file per channel, and packing a new texture. Every read, decode, pack and
//! write is an editor task; the pixel work is in [`super::channels`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use asset_export::{destination_for, write_files, Overwrite, WriteError};
use editor_task_queue::{TaskContext, TaskDescription, TaskDuration};
use gpui::*;
use rust_i18n::t;
use ui_common::asset_picker::{AssetPickedEvent, AssetPicker, AssetQuery};

use super::channels::{self, Slot, Source, Texels, ViewChannels, PRESETS};
use super::panel::AssetViewerPanel;

const TASK_CATEGORY: &str = "Texture";

#[derive(Default)]
pub(super) struct TextureTools {
    pub view: ViewChannels,
    pub pack: Option<PackTool>,
    /// The last outcome, and whether it is a failure.
    pub status: Option<(String, bool)>,
    /// A split or pack is being written.
    pub busy: bool,
    /// Files a split would replace, awaiting the user's answer.
    pub replace: Vec<PathBuf>,
    load_task: Option<Task<()>>,
    preview_task: Option<Task<()>>,
    write_task: Option<Task<()>>,
}

pub(super) struct PackTool {
    pub preset: usize,
    pub slots: [Slot; 4],
    /// The output's RGB is colour (sRGB), not data.
    pub color: bool,
    pub sources: [Option<PathBuf>; 4],
    pub pickers: [Entity<AssetPicker>; 4],
    /// Sources at preview size, by path and whether averaged as colour.
    cache: HashMap<(PathBuf, bool), Arc<Source>>,
    pub preview: Option<Texels>,
    /// The size the written texture will have.
    pub size: Option<(u32, u32)>,
    pub notes: Vec<String>,
    _subscriptions: Vec<Subscription>,
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "texture".to_string())
}

fn project_root() -> Option<PathBuf> {
    engine_state::get_project_path().map(PathBuf::from)
}

fn read_source(path: &Path) -> Result<Source, String> {
    let failed = |error: String| format!("{}: {error}", path.display());
    let bytes =
        engine_fs::virtual_fs::read_file(path).map_err(|error| failed(format!("{error:#}")))?;
    // TGA has no signature to tell it by.
    let image = match image::ImageFormat::from_path(path) {
        Ok(format @ image::ImageFormat::Tga) => {
            image::load_from_memory_with_format(&bytes, format).map_err(|error| error.to_string())
        }
        _ => helio_textures::image_files::decode(&bytes),
    }
    .map_err(failed)?;
    Ok(Source::from_image(&image))
}

/// What the written file will not keep of its sources, for the user.
fn source_notes(sources: &[Option<&Source>; 4], size: (u32, u32)) -> Vec<String> {
    let mut notes = Vec::new();
    let used = || sources.iter().flatten();
    if used().any(|source| source.full_size != size) {
        notes.push(
            t!(
                "AssetViewer.Pack.Resampled",
                width = size.0,
                height = size.1
            )
            .to_string(),
        );
    }
    let stretched = |source: &&Source| {
        source.full_size.0 as u64 * size.1 as u64 != source.full_size.1 as u64 * size.0 as u64
    };
    if used().any(stretched) {
        notes.push(t!("AssetViewer.Pack.Stretched").to_string());
    }
    if used().any(|source| source.deep) {
        notes.push(t!("AssetViewer.Pack.EightBit").to_string());
    }
    notes
}

fn per_slot<'a>(
    paths: &[Option<PathBuf>; 4],
    loaded: &'a HashMap<PathBuf, Source>,
) -> [Option<&'a Source>; 4] {
    std::array::from_fn(|i| paths[i].as_ref().and_then(|path| loaded.get(path)))
}

struct Preview {
    cache: HashMap<(PathBuf, bool), Arc<Source>>,
    texels: Texels,
    size: Option<(u32, u32)>,
    notes: Vec<String>,
}

fn build_preview(
    paths: &[Option<PathBuf>; 4],
    slots: &[Slot; 4],
    color: bool,
    mut cache: HashMap<(PathBuf, bool), Arc<Source>>,
) -> Result<Preview, String> {
    cache.retain(|(path, as_color), _| {
        *as_color == color && paths.iter().flatten().any(|p| p == path)
    });
    for path in paths.iter().flatten() {
        let key = (path.clone(), color);
        if let std::collections::hash_map::Entry::Vacant(e) = cache.entry(key) {
            let source = read_source(path)?.shrunk(channels::PREVIEW_SIZE, color);
            e.insert(Arc::new(source));
        }
    }
    let sources: [Option<&Source>; 4] = std::array::from_fn(|i| {
        let path = paths[i].clone()?;
        cache.get(&(path, color)).map(|source| source.as_ref())
    });
    let size = channels::pack_size(&sources);
    // With no texture chosen the constants are still shown.
    let (width, height) = size.unwrap_or((4, 4));
    let longer = width.max(height);
    let fit = |side: u32| {
        if longer <= channels::PREVIEW_SIZE {
            side
        } else {
            ((side as u64 * channels::PREVIEW_SIZE as u64 / longer as u64) as u32).max(1)
        }
    };
    let texels = channels::pack(slots, &sources, (fit(width), fit(height)), color);
    let notes = size.map_or_else(Vec::new, |size| source_notes(&sources, size));
    Ok(Preview {
        texels,
        size,
        notes,
        cache,
    })
}

/// Pack at full size and write `destination`. Returns the notes.
fn write_pack(
    task: &TaskContext,
    paths: &[Option<PathBuf>; 4],
    slots: &[Slot; 4],
    color: bool,
    destination: PathBuf,
    overwrite: Overwrite,
) -> Result<Vec<String>, String> {
    task.set_phase(t!("AssetViewer.Phase.ReadSources").into_owned());
    let mut loaded = HashMap::new();
    for path in paths.iter().flatten() {
        if !loaded.contains_key(path) {
            loaded.insert(path.clone(), read_source(path)?);
        }
    }
    let sources = per_slot(paths, &loaded);
    let size = channels::pack_size(&sources)
        .ok_or_else(|| t!("AssetViewer.Pack.NoSource").into_owned())?;
    task.set_phase(t!("AssetViewer.Phase.Packing").into_owned());
    let packed = channels::pack(slots, &sources, size, color);
    let keep_alpha = paths[3].is_some() || slots[3].constant != 255;
    let image = channels::packed_image(packed, keep_alpha)?;
    let bytes = materials_component::export::encode_png(&image)?;
    task.set_phase(t!("AssetViewer.Phase.Writing").into_owned());
    write_files(&[(destination, bytes)], overwrite).map_err(|error| error.to_string())?;
    Ok(source_notes(&sources, size))
}

enum Split {
    Written(Vec<String>, bool),
    Exists(Vec<PathBuf>),
}

/// Write one grey PNG per channel of `path` beside it.
fn write_split(task: &TaskContext, path: &Path, overwrite: Overwrite) -> Result<Split, String> {
    task.set_phase(t!("AssetViewer.Phase.ReadTexture").into_owned());
    let source = read_source(path)?;
    task.set_phase(t!("AssetViewer.Phase.Encoding").into_owned());
    let stem = file_stem(path);
    let mut files = Vec::new();
    for (letter, image) in channels::split(&source) {
        let name = format!("{stem}_{}.png", letter.to_ascii_lowercase());
        let bytes = materials_component::export::encode_png(&image)?;
        files.push((path.with_file_name(name), bytes));
    }
    task.set_phase(t!("AssetViewer.Phase.Writing").into_owned());
    match write_files(&files, overwrite) {
        Ok(()) => Ok(Split::Written(
            files.iter().map(|(path, _)| file_name(path)).collect(),
            source.deep,
        )),
        Err(WriteError::Exists(taken)) => Ok(Split::Exists(taken)),
        Err(error) => Err(error.to_string()),
    }
}

/// Run `work` as an editor task, which fails when it does, and give the view
/// the outcome.
fn run<R: Send + 'static>(
    cx: &mut Context<AssetViewerPanel>,
    title: String,
    duration: TaskDuration,
    work: impl FnOnce(&TaskContext) -> Result<R, String> + Send + 'static,
    apply: impl FnOnce(&mut AssetViewerPanel, Result<R, String>, &mut Context<AssetViewerPanel>)
        + 'static,
) -> Task<()> {
    let (tx, rx) = smol::channel::bounded(1);
    let description = TaskDescription::new(title, TASK_CATEGORY, duration);
    editor_task_queue::global().submit(description, move |task| {
        let outcome = work(&task);
        if let Err(error) = &outcome {
            tracing::error!("{error}");
        }
        let status = outcome.as_ref().map(|_| ()).map_err(Clone::clone);
        let _ = tx.send_blocking(outcome);
        status
    });
    cx.spawn(async move |view, cx| {
        // A closed channel is a task that panicked or was cancelled unrun:
        // the panel hears of it, so that it does not stay busy.
        let outcome = rx
            .recv()
            .await
            .unwrap_or_else(|_| Err("The task did not finish. The Tasks window says why.".into()));
        let _ = view.update(cx, |view, cx| apply(view, outcome, cx));
    })
}

impl AssetViewerPanel {
    /// The pixels the 2D viewport shows: the pack preview while packing,
    /// otherwise the open image.
    pub(super) fn shown_image(&self) -> Option<(u32, u32, &[u8])> {
        if let Some(preview) = self.tools.pack.as_ref().and_then(|p| p.preview.as_ref()) {
            return Some((preview.width, preview.height, &preview.rgba));
        }
        self.image_data
            .as_ref()
            .map(|(w, h, pixels)| (*w, *h, pixels.as_slice()))
    }

    /// Upload what [`Self::shown_image`] now gives.
    fn refresh_shown(&mut self, before: Option<(u32, u32)>, cx: &mut Context<Self>) {
        self.reupload_texture();
        let after = self.shown_image().map(|(w, h, _)| (w, h));
        if before != after {
            self.recentre();
        }
        cx.notify();
    }

    fn shown_size(&self) -> Option<(u32, u32)> {
        self.shown_image().map(|(w, h, _)| (w, h))
    }

    fn recentre(&mut self) {
        let (Some((w, h)), Some(surface)) = (self.shown_size(), self.surface_handle.as_ref())
        else {
            return;
        };
        let (vw, vh) = surface.size();
        let fit = (vw as f32 / w as f32).min(vh as f32 / h as f32);
        self.zoom = 1.0;
        self.pan_x = ((vw as f32 - w as f32 * fit) * 0.5).max(0.0);
        self.pan_y = ((vh as f32 - h as f32 * fit) * 0.5).max(0.0);
    }

    /// Read the open image in an editor task.
    pub(super) fn load_image(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_path.clone() else {
            return;
        };
        let title = format!("Load {}", file_name(&path));
        let seen = self.seen.clone();
        self.tools.load_task = Some(run(
            cx,
            title,
            TaskDuration::Short,
            move |_| {
                seen.note_file(&path);
                read_source(&path).map(|source| source.texels)
            },
            |panel, result, cx| {
                panel.asset_loading = false;
                match result {
                    Ok(texels) => {
                        let before = panel.shown_size();
                        // A reload keeps what was shown as an undo step.
                        panel.commit_edit();
                        panel.image_data = Some((texels.width, texels.height, texels.rgba));
                        panel.revision += 1;
                        panel.modified = false;
                        panel.refresh_shown(before, cx);
                    }
                    Err(error) => panel.asset_error = Some(error),
                }
                cx.notify();
            },
        ));
    }

    pub(super) fn show_channel(&mut self, channel: usize, combine: bool, cx: &mut Context<Self>) {
        if combine {
            self.tools.view.toggle(channel);
        } else {
            self.tools.view.solo(channel);
        }
        cx.notify();
    }

    pub(super) fn show_all_channels(&mut self, cx: &mut Context<Self>) {
        self.tools.view = ViewChannels::default();
        cx.notify();
    }

    // ── Split ───────────────────────────────────────────────────────────────

    pub(super) fn split_channels(&mut self, overwrite: Overwrite, cx: &mut Context<Self>) {
        let Some(path) = self.current_path.clone() else {
            return;
        };
        self.tools.replace.clear();
        self.tools.busy = true;
        self.tools.status = None;
        let title = format!("Split {}", file_name(&path));
        self.tools.write_task = Some(run(
            cx,
            title,
            TaskDuration::Long,
            move |task| write_split(task, &path, overwrite),
            |panel, result, cx| {
                panel.tools.busy = false;
                match result {
                    Ok(Split::Written(names, deep)) => {
                        let mut message =
                            t!("AssetViewer.Split.Done", files = names.join(", ")).to_string();
                        if deep {
                            message.push(' ');
                            message.push_str(&t!("AssetViewer.Pack.EightBit"));
                        }
                        panel.tools.status = Some((message, false));
                    }
                    Ok(Split::Exists(taken)) => panel.tools.replace = taken,
                    Err(error) => panel.tools.status = Some((error, true)),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    pub(super) fn cancel_replace(&mut self, cx: &mut Context<Self>) {
        self.tools.replace.clear();
        cx.notify();
    }

    // ── Pack ────────────────────────────────────────────────────────────────

    pub(super) fn open_pack(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut subscriptions = Vec::new();
        let pickers: [Entity<AssetPicker>; 4] = std::array::from_fn(|slot| {
            let picker = cx.new(|cx| {
                AssetPicker::new(
                    String::new(),
                    Vec::new(),
                    project_root(),
                    AssetQuery::texture_images(),
                    window,
                    cx,
                )
            });
            subscriptions.push(cx.subscribe_in(
                &picker,
                window,
                move |this: &mut Self, picker, _: &AssetPickedEvent, _window, cx| {
                    let selected = picker.read(cx).selected_path().to_owned();
                    let path = project_root()
                        .map_or_else(|| PathBuf::from(&selected), |root| root.join(&selected));
                    this.set_pack_source(slot, Some(path), cx);
                },
            ));
            picker
        });
        let custom = &PRESETS[0];
        self.tools.pack = Some(PackTool {
            preset: 0,
            slots: custom.slots,
            color: custom.color,
            sources: Default::default(),
            pickers,
            cache: HashMap::new(),
            preview: None,
            size: None,
            notes: Vec::new(),
            _subscriptions: subscriptions,
        });
        self.tools.status = None;
        // Start from the open texture, channel for channel.
        let current = self.current_path.clone();
        for slot in 0..4 {
            self.set_pack_source(slot, current.clone(), cx);
        }
    }

    pub(super) fn close_pack(&mut self, cx: &mut Context<Self>) {
        let before = self.shown_size();
        self.tools.pack = None;
        self.tools.preview_task = None;
        self.tools.status = None;
        self.refresh_shown(before, cx);
    }

    pub(super) fn apply_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(pack), Some(preset)) = (self.tools.pack.as_mut(), PRESETS.get(index)) else {
            return;
        };
        pack.preset = index;
        pack.slots = preset.slots;
        pack.color = preset.color;
        self.update_preview(cx);
    }

    pub(super) fn set_pack_source(
        &mut self,
        slot: usize,
        path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(pack) = self.tools.pack.as_mut() else {
            return;
        };
        // Chosen again: read the file again.
        if let Some(path) = &path {
            pack.cache.retain(|(cached, _), _| cached != path);
        }
        let mut changed = vec![slot];
        if PRESETS[pack.preset].rgb_together && slot < 3 && path.is_some() {
            changed.extend((0..3).filter(|&other| pack.sources[other].is_none()));
        }
        for slot in changed {
            pack.sources[slot] = path.clone();
            let shown = path.as_ref().map_or_else(String::new, |path| {
                let relative = project_root()
                    .and_then(|root| path.strip_prefix(root).ok().map(Path::to_path_buf));
                relative
                    .as_deref()
                    .unwrap_or(path)
                    .to_string_lossy()
                    .replace('\\', "/")
            });
            pack.pickers[slot].update(cx, |picker, cx| {
                picker.set_selected_path(shown);
                cx.notify();
            });
        }
        self.update_preview(cx);
    }

    /// Change how one output channel is made.
    pub(super) fn edit_pack_slot(
        &mut self,
        slot: usize,
        edit: impl FnOnce(&mut Slot),
        cx: &mut Context<Self>,
    ) {
        if let Some(pack) = self.tools.pack.as_mut() {
            edit(&mut pack.slots[slot]);
            self.update_preview(cx);
        }
    }

    pub(super) fn toggle_pack_color(&mut self, cx: &mut Context<Self>) {
        if let Some(pack) = self.tools.pack.as_mut() {
            pack.color = !pack.color;
            self.update_preview(cx);
        }
    }

    fn update_preview(&mut self, cx: &mut Context<Self>) {
        let Some(pack) = self.tools.pack.as_ref() else {
            return;
        };
        let (paths, slots, color) = (pack.sources.clone(), pack.slots, pack.color);
        let cache = pack.cache.clone();
        // Replacing the task drops a preview that is now out of date.
        self.tools.preview_task = Some(run(
            cx,
            t!("AssetViewer.Task.PackPreview").into_owned(),
            TaskDuration::Short,
            move |_| build_preview(&paths, &slots, color, cache),
            |panel, result, cx| {
                let before = panel.shown_size();
                let Some(pack) = panel.tools.pack.as_mut() else {
                    return;
                };
                match result {
                    Ok(preview) => {
                        pack.cache = preview.cache;
                        pack.preview = Some(preview.texels);
                        pack.size = preview.size;
                        pack.notes = preview.notes;
                        panel.tools.status = None;
                    }
                    Err(error) => {
                        pack.preview = None;
                        pack.size = None;
                        pack.notes.clear();
                        panel.tools.status = Some((error, true));
                    }
                }
                panel.refresh_shown(before, cx);
            },
        ));
        cx.notify();
    }

    /// Ask where the packed texture goes, then write it.
    pub(super) fn save_pack(&mut self, cx: &mut Context<Self>) {
        let Some(current) = self.current_path.clone() else {
            return;
        };
        if engine_fs::is_cloud_path(&current) {
            self.tools.status = Some((t!("AssetViewer.Pack.NoCloud").to_string(), true));
            cx.notify();
            return;
        }
        let directory = current.parent().map(Path::to_path_buf).unwrap_or_default();
        let suggested = format!("{}_packed.png", file_stem(&current));
        let picked = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let picked = match picked.await {
                Ok(Ok(Some(picked))) => picked,
                // Cancelled.
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => {
                    log::error!("Could not ask where to save: {error}");
                    return;
                }
            };
            let (destination, renamed) = destination_for(&picked, "png");
            // The dialog asked about replacing the name it was given, not another.
            let overwrite = if renamed {
                Overwrite::Refuse
            } else {
                Overwrite::Replace
            };
            let _ = this.update(cx, |panel, cx| {
                panel.write_packed(destination, overwrite, cx);
            });
        })
        .detach();
    }

    fn write_packed(&mut self, destination: PathBuf, overwrite: Overwrite, cx: &mut Context<Self>) {
        let Some(pack) = self.tools.pack.as_ref() else {
            return;
        };
        let (paths, slots, color) = (pack.sources.clone(), pack.slots, pack.color);
        self.tools.busy = true;
        self.tools.status = None;
        let name = file_name(&destination);
        let written = destination.clone();
        self.tools.write_task = Some(run(
            cx,
            format!("Pack {name}"),
            TaskDuration::Long,
            move |task| write_pack(task, &paths, &slots, color, destination, overwrite),
            move |panel, result, cx| {
                panel.tools.busy = false;
                match result {
                    Ok(notes) => {
                        let mut message = t!("AssetViewer.Pack.Done", file = name).to_string();
                        for note in notes {
                            message.push(' ');
                            message.push_str(&note);
                        }
                        panel.tools.status = Some((message, false));
                        if let Some(pack) = panel.tools.pack.as_mut() {
                            pack.cache.retain(|(path, _), _| path != &written);
                        }
                        if panel.current_path.as_ref() == Some(&written) {
                            panel.load_image(cx);
                        }
                    }
                    Err(error) => panel.tools.status = Some((error, true)),
                }
                cx.notify();
            },
        ));
        cx.notify();
    }
}

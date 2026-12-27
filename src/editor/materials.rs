//! Default material assignment and asset settings for native `.mesh` assets.
//!
//! The viewer edits the asset's own per-slot default materials (stored in the
//! `.mesh` metadata by `meshes_component::mesh_cache::set_default_materials`).
//! Placed `StaticMeshComponent`s inherit them for any slot they do not
//! override, so a mesh can ship with its materials already applied.
//!
//! It also edits the asset's settings (virtual geometry and its fallback's
//! error bound, stored by
//! `meshes_component::mesh_cache::set_asset_settings`), which a
//! `StaticMeshComponent` copies when it is placed for the mesh and then keeps
//! as its own per-instance properties.

use gpui::*;
use ui_common::asset_picker::{AssetPickedEvent, AssetPicker, AssetQuery};

use super::panel::AssetViewerPanel;

/// One material slot of the open `.mesh` and its picker.
pub struct MaterialSlotRow {
    pub name: String,
    pub material: String,
    pub picker: Entity<AssetPicker>,
}

/// Material-assignment state of the open `.mesh`.
pub struct MeshMaterials {
    pub rows: Vec<MaterialSlotRow>,
    pub apply_all: Entity<AssetPicker>,
    /// The asset's settings, as stored in the open `.mesh`.
    pub settings: meshes_component::mesh_cache::MeshAssetSettings,
}

fn material_queries() -> Vec<AssetQuery> {
    vec![
        AssetQuery::extension("mat"),
        AssetQuery::folder_marker(helio_mats::asset::SHADER_GRAPH_FILE),
    ]
}

fn new_picker(
    selected: String,
    window: &mut Window,
    cx: &mut Context<AssetViewerPanel>,
) -> Entity<AssetPicker> {
    let project_root = engine_state::get_project_path().map(std::path::PathBuf::from);
    cx.new(|cx| {
        AssetPicker::new(
            selected,
            Vec::new(),
            project_root,
            material_queries(),
            window,
            cx,
        )
    })
}

/// Each slot's colour, its material read now: call off the UI thread.
fn slot_colors(slots: &[meshes_component::components::StaticMeshMaterialSlot]) -> Vec<[f32; 4]> {
    slots
        .iter()
        .map(|slot| {
            meshes_component::components::resolve_slot_material(Some(slot), None)
                .row
                .base_color
        })
        .collect()
}

/// Each slot's colour before its material is read: the imported surface's.
/// Reads no file.
fn imported_colors(
    slots: &[meshes_component::components::StaticMeshMaterialSlot],
) -> Vec<[f32; 4]> {
    let unassigned: Vec<_> = slots
        .iter()
        .map(
            |slot| meshes_component::components::StaticMeshMaterialSlot {
                imported_surface: slot.imported_surface,
                ..Default::default()
            },
        )
        .collect();
    slot_colors(&unassigned)
}

impl AssetViewerPanel {
    /// Read the `.mesh`'s slots and build one picker per slot plus an
    /// "apply to all" picker. Does nothing for other file types.
    pub(crate) fn init_mesh_materials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.current_path.clone() else {
            return;
        };
        if path.extension().and_then(|e| e.to_str()) != Some("mesh") {
            return;
        }
        self.asset_loading = true;
        let entity = cx.entity().downgrade();
        let window_handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    meshes_component::mesh_files::load_mesh_asset_upload(&path).ok_or_else(|| {
                        rust_i18n::t!("AssetViewer.CouldNotReadNativeMesh", path = path.display())
                            .to_string()
                    })
                })
                .await;
            let _ = cx.update_window(window_handle, |_, window, cx| {
                let _ = entity.update(cx, |panel, cx| {
                    panel.asset_loading = false;
                    match result {
                        Ok(asset) => {
                            panel.native_mesh_asset = Some(std::sync::Arc::new(asset.clone()));
                            panel.populate_mesh_materials(asset, window, cx);
                            if panel.device.is_some() {
                                panel.begin_mesh_load(cx);
                            }
                        }
                        Err(error) => {
                            log::error!("{error}");
                            panel.asset_error = Some(error);
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn populate_mesh_materials(
        &mut self,
        asset: meshes_component::mesh_cache::MeshAssetUpload,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mesh_sections = asset
            .sections
            .iter()
            .map(|s| (s.first_index, s.index_count, s.material_slot as usize))
            .collect();
        // Say so once when the section table does not fit the geometry; the
        // draw (`render_mesh`) clamps every section to the uploaded indices.
        let index_count = asset.geometry.indices.len() as u32;
        if let Some(section) = asset
            .sections
            .iter()
            .find(|s| s.first_index.saturating_add(s.index_count) > index_count)
        {
            log::warn!(
                "{:?}: section {}+{} exceeds the mesh's {} indices; drawing the part in range",
                self.current_path,
                section.first_index,
                section.index_count,
                index_count
            );
        }
        self.slot_surfaces = asset.material_slots.iter().map(|s| s.surface).collect();
        let mut rows = Vec::new();
        for (index, slot) in asset.material_slots.iter().enumerate() {
            let picker = new_picker(slot.material_asset.clone(), window, cx);
            self.subscriptions.push(cx.subscribe_in(
                &picker,
                window,
                move |this: &mut Self, picker, _: &AssetPickedEvent, _window, cx| {
                    let selected = picker.read(cx).selected_path().to_owned();
                    this.set_slot_material(index, selected, cx);
                },
            ));
            rows.push(MaterialSlotRow {
                name: if slot.name.is_empty() {
                    rust_i18n::t!("AssetViewer.MaterialSlot", number = index + 1).to_string()
                } else {
                    slot.name.clone()
                },
                material: slot.material_asset.clone(),
                picker,
            });
        }
        let apply_all = new_picker(String::new(), window, cx);
        self.subscriptions.push(cx.subscribe_in(
            &apply_all,
            window,
            |this: &mut Self, picker, _: &AssetPickedEvent, _window, cx| {
                let selected = picker.read(cx).selected_path().to_owned();
                if !selected.is_empty() {
                    this.apply_material_to_all(selected, cx);
                }
            },
        ));
        self.mesh_materials = Some(MeshMaterials {
            rows,
            apply_all,
            settings: asset.settings,
        });
        self.refresh_slot_colors(cx);
    }

    /// Recompute each slot's preview colour from its current material: the
    /// scalar surface of a `.mat`, else the imported surface. (Shader-graph
    /// materials are not evaluated here and show the imported surface.)
    /// Reading a material waits for the disk, so it is done off the UI thread;
    /// until then a slot keeps its colour, or takes the imported one.
    pub(super) fn refresh_slot_colors(&mut self, cx: &mut Context<Self>) {
        let Some(materials) = self.mesh_materials.as_ref() else {
            return;
        };
        let slots: Vec<_> = materials
            .rows
            .iter()
            .enumerate()
            .map(
                |(index, row)| meshes_component::components::StaticMeshMaterialSlot {
                    imported_surface: self.slot_surfaces.get(index).copied().unwrap_or_default(),
                    material_asset: row.material.clone(),
                    ..Default::default()
                },
            )
            .collect();
        if self.slot_colors.len() != slots.len() {
            self.slot_colors = imported_colors(&slots);
        }
        self.slot_color_job_id = self.slot_color_job_id.wrapping_add(1);
        let job_id = self.slot_color_job_id;
        cx.spawn(async move |panel, cx| {
            let colors = cx
                .background_executor()
                .spawn(async move { slot_colors(&slots) })
                .await;
            let _ = panel.update(cx, |panel, cx| {
                if panel.slot_color_job_id == job_id {
                    panel.slot_colors = colors;
                    cx.notify();
                }
            });
        })
        .detach();
        self.rebuild_graph_draws(cx);
    }

    /// Compile a pipeline for every slot whose material is a shader graph.
    /// Needs the GPU device, so it is a no-op until the surface exists;
    /// `init_surface` calls it again once it does.
    pub(crate) fn rebuild_graph_draws(&mut self, cx: &mut Context<Self>) {
        let (
            Some(device),
            Some(queue),
            Some(config),
            Some(layout),
            Some(globals_layout),
            Some(materials),
        ) = (
            self.device.clone(),
            self.queue.clone(),
            self.surface_config.clone(),
            self.mesh_bgl.clone(),
            self.globals_layout.clone(),
            self.mesh_materials.as_ref(),
        )
        else {
            return;
        };
        let Some(root) = engine_state::get_project_path().map(std::path::PathBuf::from) else {
            return;
        };
        let vertex_layout = super::panel_render::mesh_vertex_layout();
        let material_paths = materials
            .rows
            .iter()
            .map(|row| row.material.clone())
            .collect::<Vec<_>>();
        self.graph_material_job_id = self.graph_material_job_id.wrapping_add(1);
        let job_id = self.graph_material_job_id;
        self.graph_materials_loading = true;
        let entity = cx.entity().downgrade();

        // Graph parsing, PSGC compilation, texture decoding and wgpu pipeline
        // creation can all be expensive. Keep the UI thread free while they
        // run; the viewport already paints its loading state until this result
        // is ready.
        cx.spawn(async move |_, cx| {
            let draws = cx
                .background_executor()
                .spawn(async move {
                    let context = materials_component::preview_program::GraphContext {
                        device: &device,
                        queue: &queue,
                        target_format: config.format,
                        globals_layout: &globals_layout,
                        uniform_layout: &layout,
                        depth_format: Some(wgpu::TextureFormat::Depth32Float),
                        front_face: wgpu::FrontFace::Cw,
                    };
                    material_paths
                        .into_iter()
                        .map(|material| {
                            materials_component::graph_preview::compile_graph_preview(
                                &root, &material,
                            )
                            .map(|preview| {
                                preview
                                    .and_then(|preview| {
                                        materials_component::preview_program::build(
                                            &context,
                                            &preview,
                                            &[Some(vertex_layout.clone())],
                                        )
                                    })
                                    .map_err(|error| {
                                        log::warn!("graph material {material:?}: {error}")
                                    })
                                    .ok()
                            })
                            .flatten()
                        })
                        .collect::<Vec<_>>()
                })
                .await;
            let _ = entity.update(cx, |panel, cx| {
                if panel.graph_material_job_id != job_id {
                    return;
                }
                panel.graph_draws = draws;
                panel.graph_materials_loading = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn set_slot_material(&mut self, index: usize, material: String, cx: &mut Context<Self>) {
        let Some(materials) = self.mesh_materials.as_mut() else {
            return;
        };
        let Some(row) = materials.rows.get_mut(index) else {
            return;
        };
        if row.material == material {
            return;
        }
        row.material = material;
        self.refresh_slot_colors(cx);
        self.save_mesh_materials();
        cx.notify();
    }

    fn apply_material_to_all(&mut self, material: String, cx: &mut Context<Self>) {
        let Some(materials) = self.mesh_materials.as_mut() else {
            return;
        };
        for row in &mut materials.rows {
            row.material = material.clone();
            row.picker
                .update(cx, |picker, _| picker.set_selected_path(material.clone()));
        }
        self.refresh_slot_colors(cx);
        self.save_mesh_materials();
        cx.notify();
    }

    /// Set the asset's virtual-geometry default and save it into the `.mesh`.
    /// Meshes placed from now on take it; placed ones keep their own value.
    fn set_virtual_geometry(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let (Some(path), Some(materials)) =
            (self.current_path.as_ref(), self.mesh_materials.as_mut())
        else {
            return;
        };
        if materials.settings.virtual_geometry == enabled {
            return;
        }
        let settings = meshes_component::mesh_cache::MeshAssetSettings {
            virtual_geometry: enabled,
            ..materials.settings
        };
        match meshes_component::mesh_cache::set_asset_settings(path, settings) {
            Ok(()) => materials.settings = settings,
            Err(error) => log::error!("Could not save mesh settings for {:?}: {error}", path),
        }
        cx.notify();
    }

    /// Step the asset's virtual-geometry fallback error bound through
    /// [`FALLBACK_ERRORS`] by `step` and save it into the `.mesh`. Unlike the
    /// switch, it drives the placed meshes: their fallback is cut again.
    fn step_fallback_error(&mut self, step: isize, cx: &mut Context<Self>) {
        let (Some(path), Some(materials)) =
            (self.current_path.as_ref(), self.mesh_materials.as_mut())
        else {
            return;
        };
        let current = fallback_error_index(materials.settings.vg_fallback_error);
        let next = current
            .saturating_add_signed(step)
            .min(FALLBACK_ERRORS.len() - 1);
        if next == current {
            return;
        }
        let settings = meshes_component::mesh_cache::MeshAssetSettings {
            vg_fallback_error: FALLBACK_ERRORS[next],
            ..materials.settings
        };
        match meshes_component::mesh_cache::set_asset_settings(path, settings) {
            Ok(()) => materials.settings = settings,
            Err(error) => log::error!("Could not save mesh settings for {:?}: {error}", path),
        }
        cx.notify();
    }

    /// Persist the assignments into the `.mesh`; placed meshes are told to
    /// reload by `set_default_materials`' asset-update event.
    fn save_mesh_materials(&self) {
        let (Some(path), Some(materials)) =
            (self.current_path.as_ref(), self.mesh_materials.as_ref())
        else {
            return;
        };
        let assignments: Vec<String> = materials
            .rows
            .iter()
            .map(|row| row.material.clone())
            .collect();
        if let Err(error) = meshes_component::mesh_cache::set_default_materials(path, &assignments)
        {
            log::error!("Could not save default materials for {:?}: {error}", path);
        }
    }
}

fn picker_button(
    id: String,
    label: String,
    picker: Entity<AssetPicker>,
    reveal_selection: bool,
) -> impl IntoElement {
    use ui::button::{Button, ButtonVariants as _};
    use ui::{popover::Popover, Sizable};
    let trigger = Button::new(format!("{id}-btn")).small().ghost();
    if reveal_selection {
        AssetPicker::control(picker, id, Corner::BottomRight, trigger, label).into_any_element()
    } else {
        Popover::<AssetPicker>::new(id)
            .anchor(Corner::BottomRight)
            .trigger(trigger.label(label).dropdown_caret(true))
            .content(move |_, _| picker.clone())
            .into_any_element()
    }
}

fn file_label(path: &str, empty: &str) -> String {
    if path.is_empty() {
        return empty.to_owned();
    }
    std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path)
        .to_owned()
}

/// The fallback error bounds the mesh viewer offers, as fractions of the
/// mesh's bounding radius; `None` takes the project's
/// (`project.virtual_geometry.fallback_relative_error`).
const FALLBACK_ERRORS: [Option<f32>; 8] = [
    None,
    Some(0.001),
    Some(0.0025),
    Some(0.005),
    Some(0.01),
    Some(0.02),
    Some(0.05),
    Some(0.1),
];

/// The offered bound nearest `error`.
fn fallback_error_index(error: Option<f32>) -> usize {
    let Some(error) = error else {
        return 0;
    };
    (1..FALLBACK_ERRORS.len())
        .min_by(|&a, &b| {
            let distance = |i: usize| (FALLBACK_ERRORS[i].unwrap_or(0.0) - error).abs();
            distance(a).total_cmp(&distance(b))
        })
        .unwrap_or(0)
}

/// The "Mesh Settings" section of the properties panel: the asset-level
/// defaults placed meshes are seeded from, and the error bound of the
/// mesh's virtual-geometry fallback. `None` for non-`.mesh` files.
pub fn settings_section(cx: &App, panel: &Entity<AssetViewerPanel>) -> Option<AnyElement> {
    use rust_i18n::t;
    use ui::button::{Button, ButtonVariants as _};
    use ui::switch::Switch;
    use ui::{h_flex, v_flex, ActiveTheme, Sizable};

    let materials = panel.read(cx).mesh_materials.as_ref()?;
    let muted = cx.theme().muted_foreground;
    let fallback_error = match materials.settings.vg_fallback_error {
        None => t!("AssetViewer.VgFallbackErrorProject").to_string(),
        Some(error) => format!("{:.2} %", error * 100.0),
    };
    let step =
        |id: &'static str, label: &'static str, delta: isize, panel: Entity<AssetViewerPanel>| {
            Button::new(id)
                .label(label)
                .small()
                .ghost()
                .on_click(move |_, _, cx| {
                    panel.update(cx, |panel, cx| panel.step_fallback_error(delta, cx));
                })
        };
    let fallback_row = h_flex()
        .w_full()
        .justify_between()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_xs()
                .child(t!("AssetViewer.VgFallbackError").to_string()),
        )
        .child(
            h_flex()
                .items_center()
                .gap_1()
                .child(step("mesh-vg-fallback-finer", "<", -1, panel.clone()))
                .child(div().text_xs().child(fallback_error))
                .child(step("mesh-vg-fallback-coarser", ">", 1, panel.clone())),
        );
    let panel = panel.clone();
    Some(
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("AssetViewer.MeshSettings").to_string()),
            )
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .child(t!("AssetViewer.VirtualGeometry").to_string()),
                    )
                    .child(
                        Switch::new("mesh-virtual-geometry")
                            .checked(materials.settings.virtual_geometry)
                            .on_click(move |checked: &bool, _window, cx| {
                                let checked = *checked;
                                panel.update(cx, |panel, cx| {
                                    panel.set_virtual_geometry(checked, cx)
                                });
                            }),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("AssetViewer.VirtualGeometryHint").to_string()),
            )
            .child(fallback_row)
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("AssetViewer.VgFallbackErrorHint").to_string()),
            )
            .into_any_element(),
    )
}

/// The "Default Materials" section of the properties panel: an
/// apply-to-all picker and one picker per slot. `None` for non-`.mesh` files.
pub fn materials_section(cx: &App, panel: &Entity<AssetViewerPanel>) -> Option<AnyElement> {
    use rust_i18n::t;
    use ui::{h_flex, v_flex, ActiveTheme};

    let materials = panel.read(cx).mesh_materials.as_ref()?;
    let muted = cx.theme().muted_foreground;
    let none = t!("AssetViewer.NoMaterial").to_string();
    let mut column = v_flex()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(muted)
                .child(t!("AssetViewer.DefaultMaterials").to_string()),
        )
        .child(
            h_flex()
                .w_full()
                .justify_between()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .child(t!("AssetViewer.ApplyToAllSlots").to_string()),
                )
                .child(picker_button(
                    "mesh-default-material-all".to_owned(),
                    t!("AssetViewer.ApplyToAllSlots").to_string(),
                    materials.apply_all.clone(),
                    false,
                )),
        );
    for (index, row) in materials.rows.iter().enumerate() {
        column = column.child(
            h_flex()
                .w_full()
                .justify_between()
                .items_center()
                .gap_2()
                .child(div().text_xs().child(row.name.clone()))
                .child(picker_button(
                    format!("mesh-default-material-{index}"),
                    file_label(&row.material, &none),
                    row.picker.clone(),
                    true,
                )),
        );
    }
    Some(
        column
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(t!("AssetViewer.MaterialsHint").to_string()),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui exports a `test` macro that would take `#[test]`.
    use super::imported_colors;
    use editor_task_queue::threads::{register_current_thread, ThreadRole, ThreadSpec};
    use meshes_component::components::StaticMeshMaterialSlot;

    #[test]
    fn the_colours_shown_before_the_read_open_no_file() {
        std::thread::spawn(|| {
            let _ui = register_current_thread(ThreadSpec::new("colour-ui", ThreadRole::Main));
            let count = || {
                editor_task_queue::blocking_snapshots()
                    .iter()
                    .map(|site| site.count)
                    .sum::<u64>()
            };
            let before = count();
            let colors = imported_colors(&[StaticMeshMaterialSlot {
                material_asset: "materials/named.mat".to_owned(),
                ..Default::default()
            }]);
            assert_eq!(colors.len(), 1);
            assert_eq!(count(), before);
        })
        .join()
        .unwrap();
    }
}

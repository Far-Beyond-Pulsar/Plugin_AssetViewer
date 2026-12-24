//! Live multi-user editing of a `.mesh`'s defaults: the material of each slot and the asset's settings replicate
//! field by field. Taking others' values writes nothing: the file arrives through file sync, and the next save
//! made here carries them. Images are pixels (file sync), and the camera and view modes stay on this machine.

use std::path::PathBuf;

use gpui::*;
use serde_json::{json, Value};
use ui::collab::SharedModel;

use super::panel::AssetViewerPanel;

/// The fields that replicate.
pub(crate) const SHARED_FIELDS: &[&str] = &["slots/**", "settings/**"];

impl SharedModel for AssetViewerPanel {
    fn shared_file(&self, _cx: &App) -> Option<PathBuf> {
        self.mesh_materials.as_ref()?;
        self.current_path.clone()
    }

    fn shared_snapshot(&self, _cx: &App) -> Option<Value> {
        let materials = self.mesh_materials.as_ref()?;
        let slots: Vec<Value> = materials
            .rows
            .iter()
            .enumerate()
            .map(|(index, row)| json!({ "id": index.to_string(), "material": row.material }))
            .collect();
        Some(json!({
            "slots": slots,
            "settings": {
                "virtual_geometry": materials.settings.virtual_geometry,
                "impostor": materials.settings.impostor,
                "vg_fallback_error": materials.settings.vg_fallback_error,
            },
        }))
    }

    fn shared_apply(&mut self, model: Value, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(materials) = self.mesh_materials.as_mut() else {
            return;
        };
        let mut recolour = false;
        for slot in model
            .get("slots")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let index = slot
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| id.parse::<usize>().ok());
            let material = slot.get("material").and_then(Value::as_str);
            let (Some(index), Some(material)) = (index, material) else {
                continue;
            };
            let Some(row) = materials.rows.get_mut(index) else {
                continue;
            };
            if row.material != material {
                row.material = material.to_owned();
                let material = row.material.clone();
                row.picker.update(cx, |picker, cx| {
                    picker.set_selected_path(material);
                    cx.notify();
                });
                recolour = true;
            }
        }
        if let Some(settings) = model.get("settings") {
            if let Some(enabled) = settings.get("virtual_geometry").and_then(Value::as_bool) {
                materials.settings.virtual_geometry = enabled;
            }
            if let Some(enabled) = settings.get("impostor").and_then(Value::as_bool) {
                materials.settings.impostor = enabled;
            }
            if let Some(error) = settings.get("vg_fallback_error") {
                materials.settings.vg_fallback_error = error.as_f64().map(|e| e as f32);
            }
        }
        if recolour {
            self.refresh_slot_colors(cx);
        }
        cx.notify();
    }
}

impl AssetViewerPanel {
    /// A shared mesh's tab is not built again when others save it, so read the
    /// file again here: its geometry may have changed.
    pub(super) fn follow_remote_mesh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut events = engine_fs::subscribe();
        cx.spawn_in(window, async move |this, cx| loop {
            // The bus outlives everyone, so an error means events were missed.
            let event = events.recv().await.ok();
            let alive = this.update_in(cx, |this, window, cx| {
                let ours = event.as_ref().is_none_or(|e| {
                    e.source == engine_fs::events::FsEventSource::Remote
                        && e.kind != engine_fs::FsChangeKind::Deleted
                        && this.current_path.as_ref() == Some(&e.path)
                });
                let shared = this.share.as_ref().is_some_and(|s| s.document().is_some());
                if ours && shared && this.mesh_materials.is_some() {
                    if let Some(share) = &this.share {
                        share.reloaded();
                    }
                    this.init_mesh_materials(window, cx);
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }
}

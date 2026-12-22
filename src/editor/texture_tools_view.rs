//! The controls of [`super::texture_tools`].

use asset_export::Overwrite;
use gpui::*;
use rust_i18n::t;
use ui::button::{Button, ButtonVariants as _};
use ui::{h_flex, v_flex, ActiveTheme, Disableable, Selectable, Sizable};
use ui_common::asset_picker::AssetPicker;

use super::channels::{LETTERS, PRESETS};
use super::panel::AssetViewerPanel;

fn small_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).label(label).ghost().small()
}

impl AssetViewerPanel {
    /// The R, G, B, A toggles over the 2D viewport.
    pub(super) fn render_channel_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let view = self.tools.view;
        let all = view.0 == [true; 4];
        let mut bar = h_flex()
            .gap_1()
            .p_1()
            .bg(cx.theme().background.opacity(0.9))
            .rounded(cx.theme().radius)
            .border_1()
            .border_color(cx.theme().border)
            .child(
                small_button("channel-all", t!("AssetViewer.Channel.All").to_string())
                    .selected(all)
                    .on_click(cx.listener(|panel, _, _, cx| panel.show_all_channels(cx))),
            );
        for (channel, letter) in LETTERS.into_iter().enumerate() {
            bar = bar.child(
                small_button(("channel", channel), letter)
                    .selected(!all && view.0[channel])
                    .tooltip(t!("AssetViewer.Channel.Hint").to_string())
                    .on_click(cx.listener(move |panel, event: &ClickEvent, _, cx| {
                        let keys = event.modifiers();
                        let combine = keys.shift || keys.secondary();
                        panel.show_channel(channel, combine, cx);
                    })),
            );
        }
        bar.into_any_element()
    }

    fn render_status(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (message, failed) = self.tools.status.as_ref()?;
        let color = if *failed {
            cx.theme().danger
        } else {
            cx.theme().muted_foreground
        };
        Some(
            div()
                .text_xs()
                .text_color(color)
                .child(message.clone())
                .into_any_element(),
        )
    }

    /// The split and pack controls of the properties panel.
    pub(super) fn render_texture_tools(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.tools.pack.is_some() {
            return self.render_pack(cx);
        }
        let ready = self.image_data.is_some() && !self.tools.busy;
        let mut column = v_flex()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("AssetViewer.Channel.Section").to_string()),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        small_button("split", t!("AssetViewer.Split.Button").to_string())
                            .disabled(!ready)
                            .on_click(cx.listener(|panel, _, _, cx| {
                                panel.split_channels(Overwrite::Refuse, cx)
                            })),
                    )
                    .child(
                        small_button("pack", t!("AssetViewer.Pack.Open").to_string())
                            .disabled(!ready)
                            .on_click(
                                cx.listener(|panel, _, window, cx| panel.open_pack(window, cx)),
                            ),
                    ),
            );
        if self.modified {
            column = column.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(t!("AssetViewer.Channel.SavedFile").to_string()),
            );
        }
        if !self.tools.replace.is_empty() {
            let names: Vec<String> = self
                .tools
                .replace
                .iter()
                .filter_map(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .collect();
            column = column
                .child(
                    div().text_xs().child(
                        t!("AssetViewer.Split.Exists", files = names.join(", ")).to_string(),
                    ),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            small_button("replace", t!("AssetViewer.Split.Replace").to_string())
                                .on_click(cx.listener(|panel, _, _, cx| {
                                    panel.split_channels(Overwrite::Replace, cx)
                                })),
                        )
                        .child(
                            small_button("keep", t!("AssetViewer.Split.Cancel").to_string())
                                .on_click(cx.listener(|panel, _, _, cx| panel.cancel_replace(cx))),
                        ),
                );
        }
        let status = self.render_status(cx);
        column.children(status).into_any_element()
    }

    fn render_pack(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(pack) = self.tools.pack.as_ref() else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let heading = |text: String| div().text_xs().text_color(muted).child(text);

        let mut column = v_flex()
            .gap_3()
            .child(heading(t!("AssetViewer.Pack.Presets").to_string()));
        let mut presets = v_flex().gap_1();
        for (index, preset) in PRESETS.iter().enumerate() {
            presets = presets.child(
                small_button(("preset", index), t!(preset.name).to_string())
                    .selected(pack.preset == index)
                    .on_click(cx.listener(move |panel, _, _, cx| panel.apply_preset(index, cx))),
            );
        }
        column = column.child(presets);

        let labels = PRESETS[pack.preset].labels;
        for (index, slot) in pack.slots.iter().copied().enumerate() {
            let source = pack.sources[index].as_ref();
            let picker_label = source
                .and_then(|path| path.file_name())
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| t!("AssetViewer.Pack.Choose").to_string());
            let picker = AssetPicker::control(
                pack.pickers[index].clone(),
                ("pack-source", index),
                Corner::BottomRight,
                Button::new(("pack-source-button", index)).small().ghost(),
                picker_label,
            );
            let current = small_button(
                ("pack-current", index),
                t!("AssetViewer.Pack.ThisTexture").to_string(),
            )
            .on_click(cx.listener(move |panel, _, _, cx| {
                let current = panel.current_path.clone();
                panel.set_pack_source(index, current, cx);
            }));
            let clear = small_button(
                ("pack-clear", index),
                t!("AssetViewer.Pack.NoTexture").to_string(),
            )
            .on_click(cx.listener(move |panel, _, _, cx| panel.set_pack_source(index, None, cx)));

            let mut row = h_flex().gap_1().items_center();
            if source.is_some() {
                for (channel, letter) in LETTERS.into_iter().enumerate() {
                    row = row.child(
                        small_button(("pack-channel", index * 4 + channel), letter)
                            .selected(slot.channel == channel)
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.edit_pack_slot(index, |slot| slot.channel = channel, cx)
                            })),
                    );
                }
                row = row.child(
                    small_button(
                        ("pack-invert", index),
                        t!("AssetViewer.Pack.Invert").to_string(),
                    )
                    .selected(slot.invert)
                    .on_click(cx.listener(move |panel, _, _, cx| {
                        panel.edit_pack_slot(index, |slot| slot.invert = !slot.invert, cx)
                    })),
                );
            } else {
                row = row.child(heading(t!("AssetViewer.Pack.Value").to_string()));
                for (step, value) in [0u8, 128, 255].into_iter().enumerate() {
                    row = row.child(
                        small_button(("pack-value", index * 3 + step), value.to_string())
                            .selected(slot.constant == value)
                            .on_click(cx.listener(move |panel, _, _, cx| {
                                panel.edit_pack_slot(index, |slot| slot.constant = value, cx)
                            })),
                    );
                }
            }

            column = column.child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child(format!(
                        "{}: {}",
                        LETTERS[index],
                        t!(labels[index])
                    )))
                    .child(picker)
                    .child(h_flex().gap_1().child(current).child(clear))
                    .child(row),
            );
        }

        column = column.child(
            small_button("pack-color", t!("AssetViewer.Pack.Colour").to_string())
                .selected(pack.color)
                .tooltip(t!("AssetViewer.Pack.ColourHint").to_string())
                .on_click(cx.listener(|panel, _, _, cx| panel.toggle_pack_color(cx))),
        );
        if let Some((width, height)) = pack.size {
            column = column.child(heading(format!("{width} x {height}")));
        }
        for note in &pack.notes {
            column = column.child(heading(note.clone()));
        }
        if self.modified {
            column = column.child(heading(t!("AssetViewer.Channel.SavedFile").to_string()));
        }
        let ready = pack.size.is_some() && !self.tools.busy;
        column = column.child(
            h_flex()
                .gap_2()
                .child(
                    Button::new("pack-save")
                        .label(t!("AssetViewer.Pack.Save").to_string())
                        .primary()
                        .small()
                        .disabled(!ready)
                        .on_click(cx.listener(|panel, _, _, cx| panel.save_pack(cx))),
                )
                .child(
                    small_button("pack-close", t!("AssetViewer.Pack.Close").to_string())
                        .on_click(cx.listener(|panel, _, _, cx| panel.close_pack(cx))),
                ),
        );
        let status = self.render_status(cx);
        column.children(status).into_any_element()
    }
}

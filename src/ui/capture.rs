//! Opt-in visual regression captures from the framebuffer, including OpenGL.
use eframe::egui;
pub(crate) fn position() -> Option<egui::Pos2> {
    let coordinates = std::env::var("RUST_PLAYER_CAPTURE_POSITION").ok()?;
    let (x, y) = coordinates.split_once(',')?;
    Some(egui::pos2(x.parse().ok()?, y.parse().ok()?))
}

pub(crate) fn record(ctx: &egui::Context, player: &mut crate::Player) {
    if !crate::paths::data_dir().portable || std::env::var_os("RUST_PLAYER_CAPTURE").is_none() {
        return;
    }
    let id = egui::Id::new("capture-stage");
    let (mut step, mut count) = ctx
        .data(|d| d.get_temp::<(usize, u32)>(id))
        .unwrap_or_default();
    let sizes = [[800., 520.], [1120., 680.], [1500., 900.]];
    let compare = std::env::var_os("RUST_PLAYER_CAPTURE_THEMES").is_some();
    let presets = crate::theme::Theme::PRESETS;
    let docs = std::env::var_os("RUST_PLAYER_CAPTURE_DOCS").is_some();
    let total = if docs {
        7
    } else if compare {
        presets.len() + 2
    } else {
        sizes.len()
    };
    if step >= total {
        return;
    }
    if count == 0 {
        let size = if docs {
            player.album_grid.enabled = step == 1;
            player.facets_expanded = step == 5;
            player.album_list.open = step == 6;
            player.dialogs.appearance_tab = match step {
                3 => crate::settings::AppearanceTab::Style,
                4 => crate::settings::AppearanceTab::Wallpaper,
                _ => crate::settings::AppearanceTab::Themes,
            };
            player.dialogs.settings_page = (2..=4)
                .contains(&step)
                .then_some(crate::settings::Page::Appearance);
            sizes[1]
        } else if compare {
            if let Some((_, theme)) = presets.get(step) {
                player.library.theme = *theme;
                crate::apply_ui_chrome(ctx, *theme);
            } else {
                player.library.theme = presets[0].1;
                crate::apply_ui_chrome(ctx, presets[0].1);
                player.dialogs.settings_page = Some(if step == presets.len() {
                    crate::settings::Page::General
                } else {
                    crate::settings::Page::Appearance
                });
            }
            sizes[1]
        } else {
            sizes[step]
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size.into()));
    }
    count += 1;
    if count == 20 {
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
    }
    let img = ctx.input(|i| {
        i.events.iter().find_map(|e| {
            if let egui::Event::Screenshot { image, .. } = e {
                Some(image.clone())
            } else {
                None
            }
        })
    });
    if let Some(img) = img {
        let path = crate::paths::data_dir().folder.join(if docs {
            format!(
                "{}.png",
                [
                    "library",
                    "albums",
                    "appearance",
                    "style",
                    "wallpaper",
                    "filters",
                    "album-list"
                ][step]
            )
        } else if compare {
            format!("view-{step}.png")
        } else {
            format!("{}.png", sizes[step][0])
        });
        let pixels: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
        image::save_buffer(
            path,
            &pixels,
            img.width() as u32,
            img.height() as u32,
            image::ColorType::Rgba8,
        )
        .expect("save test capture");
        step += 1;
        count = 0;
        if step == total {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    ctx.data_mut(|d| d.insert_temp(id, (step, count)));
    ctx.request_repaint_after(std::time::Duration::from_millis(32));
}

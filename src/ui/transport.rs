use crate::*;

pub(crate) fn volume_slider(ui: &mut egui::Ui, volume: &mut f32) -> egui::Response {
    let mut response = ui.add_sized(
        egui::vec2(190.0, ui.spacing().interact_size.y),
        egui::Slider::new(volume, 0.0..=1.0)
            .text("Volume")
            .custom_formatter(|value, decimals| {
                let mut label = egui::emath::format_with_decimals_in_range(value, decimals);
                // Wheel steps can leave a value just below 1 that still rounds to 1.000.
                if let Some((whole @ ("0" | "1"), fractional)) = label.split_once('.')
                    && fractional.bytes().all(|digit| digit == b'0')
                {
                    label.truncate(whole.len());
                }
                label
            }),
    );
    volume_wheel(ui, volume, &mut response);
    response
}

pub(crate) struct VolumeResponse {
    pub(crate) response: egui::Response,
    pub(crate) speaker_clicked: bool,
}

pub(crate) fn desk_volume(ui: &mut egui::Ui, volume: &mut f32, is_muted: bool) -> VolumeResponse {
    use egui::{Align2, Sense, Stroke, pos2, vec2};

    let (label, label_response) = ui.allocate_exact_size(vec2(35.0, 24.0), Sense::hover());
    let slider = ui
        .scope(|ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 25.0).clamp(52.0, 85.0);
            ui.spacing_mut().interact_size.y = 20.0;
            // Keep egui's mouse and keyboard handling; paint the compact track separately.
            ui.set_opacity(0.0);
            ui.add(
                egui::Slider::new(volume, 0.0..=1.0)
                    .show_value(false)
                    .step_by(0.01)
                    .handle_shape(egui::style::HandleShape::Circle),
            )
        })
        .inner;
    let (speaker, speaker_response) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::click());
    let mut response = slider
        .clone()
        .union(label_response)
        .union(speaker_response.clone())
        .on_hover_text(if is_muted {
            "Unmute"
        } else {
            "Mute · scroll to adjust"
        });
    volume_wheel(ui, volume, &mut response);

    let mut accent = ui.visuals().selection.stroke.color;
    let muted = ui.visuals().weak_text_color();
    if !response.enabled() {
        accent = muted;
    }
    let painter = ui.painter();
    painter.text(
        label.right_center(),
        Align2::RIGHT_CENTER,
        format!("{:.0}%", *volume * 100.0),
        egui::TextStyle::Small.resolve(ui.style()),
        ui.visuals().text_color(),
    );
    let track = slider.rect.x_range().shrink(slider.rect.height() / 2.5);
    let y = slider.rect.center().y;
    let knob = pos2(egui::lerp(track, *volume), y);
    painter.hline(
        track,
        y,
        Stroke::new(3.0_f32, ui.visuals().window_stroke.color),
    );
    if *volume > 0.0 && !is_muted {
        painter.hline(track.min..=knob.x, y, Stroke::new(3.0_f32, accent));
    }
    painter.circle_filled(
        knob,
        if slider.hovered() || slider.dragged() {
            4.5
        } else {
            3.5
        },
        accent,
    );
    if slider.has_focus() {
        painter.circle_stroke(knob, 6.0, Stroke::new(1.0_f32, accent));
    }

    let center = speaker.center();
    let outline = [
        (-6.0, -2.0),
        (-3.0, -2.0),
        (0.0, -5.0),
        (0.0, 5.0),
        (-3.0, 2.0),
        (-6.0, 2.0),
        (-6.0, -2.0),
    ];
    painter.add(egui::Shape::line(
        outline
            .into_iter()
            .map(|(x, y)| center + vec2(x, y))
            .collect(),
        Stroke::new(1.0_f32, muted),
    ));
    if *volume > 0.0 && !is_muted {
        painter.add(egui::Shape::line(
            vec![
                center + vec2(3.0, -3.0),
                center + vec2(5.0, 0.0),
                center + vec2(3.0, 3.0),
            ],
            Stroke::new(1.0_f32, muted),
        ));
    }
    if is_muted {
        painter.line_segment(
            [center + vec2(-7.0, -7.0), center + vec2(7.0, 7.0)],
            Stroke::new(1.6_f32, ui.visuals().text_color()),
        );
    }
    VolumeResponse {
        response,
        speaker_clicked: speaker_response.clicked(),
    }
}

fn volume_wheel(ui: &egui::Ui, volume: &mut f32, response: &mut egui::Response) {
    if response.enabled() && response.hovered() {
        let steps: f32 = ui.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                        egui::MouseWheelUnit::Point => delta.y / 24.0,
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
                    }),
                    _ => None,
                })
                .sum()
        });
        let adjusted = (*volume + steps * 0.02).clamp(0.0, 1.0);
        if adjusted != *volume {
            *volume = adjusted;
            response.mark_changed();
            ui.ctx().request_repaint();
        }
    }
}

pub(crate) fn seek_bar(
    ui: &mut egui::Ui,
    elapsed: Duration,
    duration: Duration,
    waveform: Option<&[u8]>,
) -> Option<Duration> {
    use egui::{Align2, CursorIcon, FontId, PointerButton, Sense, vec2};

    let height = if waveform.is_some() { 20.0 } else { 14.0 };
    let (rect, response) = ui.allocate_exact_size(
        vec2(ui.available_width().max(1.0), height),
        Sense::click_and_drag(),
    );
    let rail = if waveform.is_some() {
        rect.shrink2(vec2(38.0, 1.0))
    } else {
        rect.shrink2(vec2(38.0, (height - 3.0) * 0.5))
    };
    let position = response.interact_pointer_pos().map(|pointer| {
        let fraction = ((pointer.x - rail.left()) / rail.width().max(1.0)).clamp(0.0, 1.0);
        duration.mul_f64(f64::from(fraction))
    });
    let button = PointerButton::Primary;
    let commit = response.clicked_by(button) || response.drag_stopped_by(button);
    let preview = if commit || response.dragged_by(button) {
        position.unwrap_or(elapsed)
    } else {
        elapsed
    };
    let fraction = (preview.as_secs_f64() / duration.as_secs_f64()).clamp(0.0, 1.0) as f32;
    let painter = ui.painter();
    if let Some(peaks) = waveform {
        draw_waveform(
            painter,
            rail,
            peaks,
            fraction,
            ui.visuals().selection.stroke.color,
            ui.visuals().weak_text_color().gamma_multiply(0.55),
        );
    } else {
        painter.rect_filled(rail, 2.0, ui.visuals().window_stroke.color);
    }
    if waveform.is_none() && fraction > 0.0 {
        let mut fill = rail;
        fill.max.x = rail.left() + rail.width() * fraction;
        painter.rect_filled(fill, 2.0, ui.visuals().selection.stroke.color);
    }
    if response.hovered() || response.dragged() || response.has_focus() {
        painter.circle_filled(
            egui::pos2(rail.left() + rail.width() * fraction, rail.center().y),
            4.5,
            ui.visuals().selection.stroke.color,
        );
    }
    painter.text(
        rect.left_center(),
        Align2::LEFT_CENTER,
        time(preview),
        FontId::proportional(10.5),
        ui.visuals().weak_text_color(),
    );
    painter.text(
        rect.right_center(),
        Align2::RIGHT_CENTER,
        time(duration),
        FontId::proportional(10.5),
        ui.visuals().weak_text_color(),
    );
    if let Some(mouse) = response
        .hover_pos()
        .filter(|m| rail.x_range().contains(m.x))
    {
        let t = ((mouse.x - rail.left()) / rail.width().max(1.)).clamp(0., 1.);
        let at = duration.mul_f64(f64::from(t));
        let color = ui.visuals().text_color();
        painter.vline(
            mouse.x,
            rail.top() - 3.0..=rail.bottom() + 3.,
            egui::Stroke::new(1.0_f32, color),
        );
        let hint =
            egui::Rect::from_center_size(egui::pos2(mouse.x, rail.top() - 16.), vec2(60., 21.));
        let front = ui
            .ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Tooltip, response.id));
        front.rect_filled(hint, 5., color);
        front.text(
            hint.center(),
            Align2::CENTER_CENTER,
            time(at),
            FontId::proportional(11.5),
            ui.visuals().panel_fill,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand);
    if commit { position } else { None }
}

/// Mirrored peak bars, 2 px wide with a 1 px gap; the played part in `played`.
fn draw_waveform(
    painter: &egui::Painter,
    rail: egui::Rect,
    peaks: &[u8],
    fraction: f32,
    played: egui::Color32,
    rest: egui::Color32,
) {
    const STEP: f32 = 3.0;
    if peaks.is_empty() {
        return;
    }
    // Quiet recordings still fill the bar: scale to the loudest peak.
    let loudest = f32::from(peaks.iter().copied().max().unwrap_or(0).max(1));
    let columns = (rail.width() / STEP).floor().max(1.0) as usize;
    let split = rail.left() + rail.width() * fraction;
    for column in 0..columns {
        let first = (column * peaks.len() / columns).min(peaks.len() - 1);
        let end = ((column + 1) * peaks.len() / columns).clamp(first + 1, peaks.len());
        let peak = f32::from(peaks[first..end].iter().copied().max().unwrap_or(0)) / loudest;
        let x = rail.left() + column as f32 * STEP;
        let bar = egui::Rect::from_center_size(
            egui::pos2(x + 1.0, rail.center().y),
            egui::vec2(2.0, (peak * rail.height()).max(1.0)),
        );
        painter.rect_filled(bar, 0.0, if x + 1.0 <= split { played } else { rest });
    }
}

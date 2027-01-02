use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use game_engine::{
    Entity, FrameProfile, InputButton, InputState, KeyCode, RigidBody2d, Sprite, TextRun,
    Transform, UiButton, UiEvent, UiFrame, UiId, UiItem, UiPanel, UiRect, UiResponse, UiState,
    Vec2, World, logical_viewport,
};

use super::hud::centered_label;

const HISTORY: usize = 120;
const BUDGET_MS: f32 = 1000.0 / 60.0;
const PREVIOUS: UiId = UiId(101);
const NEXT: UiId = UiId(102);

#[derive(Default)]
pub(crate) struct DebugUi {
    pub(crate) visible: bool,
    pub(crate) rtt: Option<Duration>,
    pub(crate) snapshot_at: Option<Instant>,
    pub(crate) response: UiResponse,
    samples: VecDeque<FrameProfile>,
    pointer: UiState,
    selected: Option<Entity>,
    count: usize,
    timing: String,
    network: String,
    entity: String,
}

impl DebugUi {
    pub(crate) fn clear_network(&mut self) {
        self.rtt = None;
        self.snapshot_at = None;
    }

    pub(crate) fn update(
        &mut self,
        input: &InputState,
        world: &World,
        profile: FrameProfile,
        correction: Option<(f32, bool)>,
        available: bool,
    ) {
        if profile.interval.is_zero() {
            self.samples.clear();
        } else {
            if self.samples.len() == HISTORY {
                self.samples.pop_front();
            }
            self.samples.push_back(profile);
        }

        if available && input.button(InputButton::Key(KeyCode::F2)).pressed {
            self.visible = !self.visible;
        }
        if !self.visible || !available {
            self.pointer.cancel();
            self.response = UiResponse::default();
            return;
        }

        let mut entities: Vec<_> = world.entities().collect();
        entities.sort_unstable();
        self.count = entities.len();
        self.response = self.pointer.update(input, &buttons(input, self.count));
        self.selected = if entities.is_empty() {
            None
        } else {
            let index = self
                .selected
                .and_then(|entity| entities.binary_search(&entity).ok())
                .unwrap_or(0);
            let index = match self.response.event {
                Some(UiEvent::Clicked(PREVIOUS)) => (index + entities.len() - 1) % entities.len(),
                Some(UiEvent::Clicked(NEXT)) => (index + 1) % entities.len(),
                _ => index,
            };
            Some(entities[index])
        };
        self.entity = inspect(world, self.selected);
        let mut intervals: Vec<_> = self.samples.iter().map(|sample| sample.interval).collect();
        intervals.sort_unstable();
        let percentile = |percent| {
            if intervals.is_empty() {
                0.0
            } else {
                milliseconds(intervals[percentile_index(intervals.len(), percent)])
            }
        };
        let over = intervals
            .iter()
            .filter(|&&value| milliseconds(value) > BUDGET_MS)
            .count();
        self.timing = format!(
            "FRAME P50 {:.2} P95 {:.2} P99 {:.2} MS\nOVER 16.67 MS {}/{}\nCPU FIXED {:.2} UPDATE {:.2} RENDER {:.2} MS",
            percentile(50),
            percentile(95),
            percentile(99),
            over,
            intervals.len(),
            milliseconds(profile.fixed),
            milliseconds(profile.update),
            milliseconds(profile.render),
        );
        let value = |sample: Option<Duration>| {
            sample.map_or_else(|| "-".to_owned(), |d| format!("{:.1}", milliseconds(d)))
        };
        let age = self
            .snapshot_at
            .map(|instant| Instant::now().saturating_duration_since(instant));
        let correction = correction.map_or_else(
            || "-".into(),
            |(amount, snap)| format!("{amount:.3}{}", if snap { " SNAP" } else { "" }),
        );
        self.network = format!(
            "RTT {} MS  RX AGE {} MS  CORRECTION {correction}",
            value(self.rtt),
            value(age)
        );
    }

    pub(crate) fn append<'a>(&'a self, input: &InputState, frame: &mut UiFrame<'a>) {
        let Some(rect) = panel(input) else {
            return;
        };
        let origin = rect.position;
        frame
            .items
            .push(rectangle(rect, [0.018, 0.035, 0.065, 0.96]));
        let graph_height = 55.0;
        let width = rect.size.x - 16.0;
        let bottom = 78.0;
        let stride = width / HISTORY as f32;
        for (index, sample) in self.samples.iter().enumerate() {
            let interval = milliseconds(sample.interval);
            let height = (interval / (BUDGET_MS * 3.0)).min(1.0) * graph_height;
            let position = origin + Vec2::new(8.0 + index as f32 * stride, bottom - height);
            let color = if interval > BUDGET_MS {
                [0.90, 0.34, 0.16, 1.0]
            } else {
                [0.20, 0.68, 0.90, 1.0]
            };
            frame.items.push(rectangle(
                UiRect {
                    position,
                    size: Vec2::new(stride, height),
                },
                color,
            ));
        }
        frame.items.push(rectangle(
            UiRect {
                position: origin + Vec2::new(8.0, bottom - graph_height / 3.0),
                size: Vec2::new(width, 1.0),
            },
            [0.85, 0.85, 0.85, 0.75],
        ));
        for (text, y) in [
            ("DEBUG / FRAME INTERVAL", 7.0),
            (&self.timing, 86.0),
            (&self.network, 124.0),
            (&self.entity, 171.0),
        ] {
            let length = text.lines().map(str::len).max().unwrap_or(1).max(1);
            frame.items.push(UiItem::Text(TextRun {
                text,
                position: origin + Vec2::new(8.0, y),
                scale: (width / (6.0 * length as f32)).min(1.35),
                color: [0.92, 0.95, 1.0, 1.0],
            }));
        }
        frame.items.extend(buttons(input, self.count).items);
    }
}

fn percentile_index(count: usize, percent: usize) -> usize {
    (count * percent).div_ceil(100) - 1
}

fn milliseconds(duration: Duration) -> f32 {
    duration.as_secs_f32() * 1000.0
}

fn panel(input: &InputState) -> Option<UiRect> {
    let viewport = logical_viewport(input.window_size(), input.scale_factor());
    (viewport.x >= 280.0 && viewport.y >= 311.0).then(|| {
        let width = (viewport.x - 16.0).min(456.0);
        UiRect {
            position: Vec2::new(viewport.x - width - 8.0, 72.0),
            size: Vec2::new(width, 231.0),
        }
    })
}

fn rectangle(rect: UiRect, color: [f32; 4]) -> UiItem<'static> {
    UiItem::Panel(UiPanel { rect, color })
}

fn buttons(input: &InputState, count: usize) -> UiFrame<'static> {
    let mut frame = UiFrame::default();
    if let Some(panel) = panel(input)
        && count > 1
    {
        for (id, label, x) in [(PREVIOUS, "PREV ENTITY", 8.0), (NEXT, "NEXT ENTITY", 115.0)] {
            let rect = UiRect {
                position: panel.position + Vec2::new(x, 141.0),
                size: Vec2::new(101.0, 23.0),
            };
            frame.items.push(UiItem::Button(UiButton {
                id,
                rect,
                label: centered_label(label, rect, 1.5),
                normal: [0.040, 0.090, 0.165, 1.0],
                hovered: [0.08, 0.19, 0.32, 1.0],
                pressed: [0.025, 0.065, 0.125, 1.0],
            }));
        }
    }
    frame
}

fn inspect(world: &World, selected: Option<Entity>) -> String {
    use std::fmt::Write as _;

    let Some(entity) = selected else {
        return "NO LIVE ENTITIES".into();
    };
    let mut names: Vec<_> = world
        .component_names(entity)
        .map(|name| name.rsplit("::").next().unwrap_or(name))
        .collect();
    names.sort_unstable();
    let mut text = format!("{entity:?}\n{}", names.join(" / "));
    if let Some(transform) = world.get::<Transform>(entity) {
        let p = transform.position;
        let _ = write!(text, "\nPOSITION {:.2} {:.2} {:.2}", p.x, p.y, p.z);
    }
    if let Some(body) = world.get::<RigidBody2d>(entity) {
        let _ = write!(
            text,
            "\nVELOCITY {:.2} {:.2}",
            body.velocity.x, body.velocity.y
        );
    }
    if let Some(sprite) = world.get::<Sprite>(entity) {
        let _ = write!(
            text,
            "\nSPRITE {:.2} X {:.2}  LAYER {}",
            sprite.size.x, sprite.size.y, sprite.layer
        );
    }
    text.to_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_profiler_windows_include_outliers_in_upper_percentiles() {
        assert_eq!(percentile_index(2, 50), 0);
        assert_eq!(percentile_index(2, 95), 1);
        assert_eq!(percentile_index(120, 99), 118);
    }

    #[test]
    fn inspection_reports_live_components_without_debug_bounds() {
        struct Hidden;
        let mut world = World::new();
        let entity = world.spawn();
        world.insert(entity, Hidden).unwrap();
        assert!(inspect(&world, Some(entity)).contains("HIDDEN"));
        world.remove::<Hidden>(entity);
        assert!(!inspect(&world, Some(entity)).contains("HIDDEN"));
        world.despawn(entity);
        assert_eq!(world.entities().count(), 0);
    }
}

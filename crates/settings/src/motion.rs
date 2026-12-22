//! Movement. Everything that changes place or strength follows its target like a
//! critically damped spring: it starts at once, never overshoots, and keeps its
//! speed when the target changes on the way.

use std::sync::OnceLock;

use eframe::egui::{Context, Id};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

/// Seconds until a movement looks finished.
pub const QUICK: f32 = 0.12;
pub const CALM: f32 = 0.2;

#[derive(Clone, Copy)]
struct Spring {
    value: f32,
    speed: f32,
    pass: u64,
}

impl Spring {
    fn step(&mut self, target: f32, time: f32, dt: f32) {
        // A critically damped spring has covered 98 % of the way at 5.8 / omega.
        let omega = 5.8 / time;
        let (offset, decay) = (self.value - target, (-omega * dt).exp());
        let change = (self.speed + omega * offset) * dt;
        self.value = target + (offset + change) * decay;
        self.speed = (self.speed - omega * change) * decay;
    }
}

/// The value on its way to `target`. Something that was not on screen a moment
/// ago starts at its target.
pub fn follow(ctx: &Context, id: Id, target: f32, time: f32) -> f32 {
    follow_from(ctx, id, target, target, time)
}

/// Goes from 0 to 1 when something comes on screen.
pub fn appear(ctx: &Context, id: Id, time: f32) -> f32 {
    follow_from(ctx, id, 0.0, 1.0, time)
}

fn follow_from(ctx: &Context, id: Id, start: f32, target: f32, time: f32) -> f32 {
    let id = id.with("spring");
    let pass = ctx.cumulative_pass_nr();
    // A value that is not a number would never arrive anywhere again.
    let known = ctx.data(|d| d.get_temp::<Spring>(id));
    let known = known.filter(|s| s.pass + 1 >= pass && s.value.is_finite());
    let mut spring = known.unwrap_or(Spring { value: start, speed: 0.0, pass });
    if spring.pass != pass {
        spring.step(target, time, ctx.input(|i| i.stable_dt).min(0.05));
        spring.pass = pass;
    }
    let scale = target.abs().max(1.0);
    if !allowed() || ((spring.value - target).abs() + spring.speed.abs() * 0.01) < 0.001 * scale {
        spring.value = target;
        spring.speed = 0.0;
    } else {
        ctx.request_repaint();
    }
    ctx.data_mut(|d| d.insert_temp(id, spring));
    spring.value
}

pub fn follow_bool(ctx: &Context, id: Id, on: bool, time: f32) -> f32 {
    follow(ctx, id, on as u8 as f32, time)
}

/// Windows has a switch for people who do not want movement.
fn allowed() -> bool {
    static ALLOWED: OnceLock<bool> = OnceLock::new();
    *ALLOWED.get_or_init(|| {
        let mut on = 1i32;
        // SAFETY: this request writes one BOOL.
        let asked = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut on).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
        };
        asked.is_err() || on != 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_spring_arrives_without_overshooting() {
        let mut spring = Spring { value: 0.0, speed: 0.0, pass: 0 };
        for _ in 0..12 {
            spring.step(1.0, CALM, 1.0 / 60.0);
            assert!((0.0..=1.0).contains(&spring.value));
        }
        assert!(spring.value > 0.97);
    }

    #[test]
    fn it_recovers_from_a_target_without_a_place() {
        let (ctx, id) = (Context::default(), Id::unique("test"));
        let mut last = 0.0;
        for target in [5.0, f32::INFINITY, 5.0, 5.0] {
            let mut output = ctx.run_ui(Default::default(), |ui| {
                last = follow(ui.ctx(), id, target, QUICK);
            });
            output.textures_delta.clear();
        }
        assert_eq!(last, 5.0);
    }

    #[test]
    fn long_frames_do_not_break_it() {
        let mut spring = Spring { value: 0.0, speed: 0.0, pass: 0 };
        for _ in 0..10 {
            spring.step(1.0, QUICK, 0.05);
            assert!((0.0..=1.0).contains(&spring.value));
        }
    }
}

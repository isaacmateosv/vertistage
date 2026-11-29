//! Virtual gimbal: turns a jittery aim point into smooth, operator-like viewport motion.
//!
//! Each axis is a small motion controller:
//!
//! * **Hysteresis dead zone** — the viewport ignores micro-jitter until the subject leaves the
//!   dead zone, then keeps moving until the subject is re-centred (like a camera operator).
//! * **PID + velocity feed-forward** — closes the error; feed-forward of the subject's own
//!   velocity removes trailing lag on walking subjects. An EMA `alpha` maps onto `kp`.
//! * **Braking-aware limits** — speed never exceeds `max_speed` nor what can be shed before the
//!   target (`v ≤ √(2·a·d)`), and acceleration never exceeds `max_accel`, so pans have no
//!   overshoot and no whip.
//! * **Hard snap** — scene cuts jump straight to the new subject instead of panning across.
//!
//! Positions are viewport *centres* in canvas pixels; speeds are stored resolution-independent
//! (canvas widths per second) so one profile behaves the same on 720p and 4K sources.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::geometry::{RectF, ViewportGeometry};

/// Largest simulation step; longer frame hitches are clamped so the viewport never teleports.
const MAX_DT: f64 = 0.25;
/// Once engaged, the axis disengages when the error falls below this fraction of the dead zone.
const RECENTER_FRACTION: f64 = 0.2;
/// Reference frame rate for converting an EMA `alpha` into a proportional gain.
pub const ALPHA_REFERENCE_FPS: f64 = 30.0;

/// Tunable physics of the virtual gimbal (persisted in profiles).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
pub struct GimbalParams {
    /// Dead zone as a fraction of the viewport width (`0.0..=0.45`).
    pub deadzone: f64,
    /// Proportional gain in 1/s: how fast the remaining error is closed.
    pub kp: f64,
    /// Integral gain (removes steady-state error on slow drifts; usually 0).
    pub ki: f64,
    /// Derivative gain (damps sudden aim changes; usually 0).
    pub kd: f64,
    /// Fraction (`0.0..=1.0`) of the subject's velocity fed forward while following.
    pub feedforward: f64,
    /// Maximum pan speed in canvas widths per second.
    pub max_speed: f64,
    /// Maximum acceleration in canvas widths per second².
    pub max_accel: f64,
    /// Vertical headroom as a fraction of the crop height, applied when the crop can move
    /// vertically (positive values leave more space above the subject).
    pub headroom: f64,
    /// Speed multiplier (`0.05..=1.0`) for fallback glides (return to centre, home anchor).
    pub fallback_speed: f64,
}

impl Default for GimbalParams {
    fn default() -> Self {
        Self {
            deadzone: 0.06,
            kp: 3.5,
            ki: 0.0,
            kd: 0.0,
            feedforward: 0.6,
            max_speed: 0.55,
            max_accel: 1.6,
            headroom: 0.08,
            fallback_speed: 0.35,
        }
    }
}

impl GimbalParams {
    /// Proportional gain equivalent to an exponential moving average with factor `alpha`
    /// applied once per frame at `fps`.
    pub fn kp_from_alpha(alpha: f64, fps: f64) -> f64 {
        let alpha = if alpha.is_finite() {
            alpha.clamp(1e-4, 0.9999)
        } else {
            0.15
        };
        -(1.0 - alpha).ln() * fps.max(1.0)
    }

    /// Inverse of [`kp_from_alpha`](Self::kp_from_alpha).
    pub fn alpha_from_kp(kp: f64, fps: f64) -> f64 {
        1.0 - (-kp.max(0.0) / fps.max(1.0)).exp()
    }

    /// Copy with every field forced into its supported range (non-finite values → defaults).
    #[must_use]
    pub fn sanitized(self) -> Self {
        let d = Self::default();
        let fix = |v: f64, default: f64, min: f64, max: f64| {
            if v.is_finite() {
                v.clamp(min, max)
            } else {
                default
            }
        };
        Self {
            deadzone: fix(self.deadzone, d.deadzone, 0.0, 0.45),
            kp: fix(self.kp, d.kp, 0.05, 60.0),
            ki: fix(self.ki, d.ki, 0.0, 20.0),
            kd: fix(self.kd, d.kd, 0.0, 5.0),
            feedforward: fix(self.feedforward, d.feedforward, 0.0, 1.0),
            max_speed: fix(self.max_speed, d.max_speed, 0.01, 10.0),
            max_accel: fix(self.max_accel, d.max_accel, 0.01, 50.0),
            headroom: fix(self.headroom, d.headroom, -0.5, 0.5),
            fallback_speed: fix(self.fallback_speed, d.fallback_speed, 0.05, 1.0),
        }
    }
}

/// Where the gimbal should point, in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AimPoint {
    pub x: f64,
    pub y: f64,
    /// Subject velocity in px/s (feed-forward and extrapolation).
    pub vx: f64,
    pub vy: f64,
    /// Fallback glide: move at the reduced fallback speed.
    pub glide: bool,
}

impl AimPoint {
    pub const fn at(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            vx: 0.0,
            vy: 0.0,
            glide: false,
        }
    }

    pub const fn glide_to(x: f64, y: f64) -> Self {
        Self {
            x,
            y,
            vx: 0.0,
            vy: 0.0,
            glide: true,
        }
    }

    /// Projects the aim forward by `seconds` using its velocity.
    #[must_use]
    pub fn extrapolated(self, seconds: f64) -> Self {
        if !seconds.is_finite() || seconds <= 0.0 {
            return self;
        }
        Self {
            x: self.x + self.vx * seconds,
            y: self.y + self.vy * seconds,
            ..self
        }
    }

    fn is_finite(&self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.vx.is_finite() && self.vy.is_finite()
    }
}

#[derive(Debug, Clone, Copy)]
struct AxisLimits {
    min: f64,
    max: f64,
    vmax: f64,
    amax: f64,
    deadzone: f64,
}

#[derive(Debug, Clone, Copy, Default)]
struct Axis {
    pos: f64,
    vel: f64,
    integral: f64,
    prev_error: f64,
    engaged: bool,
}

impl Axis {
    fn snap(&mut self, target: f64, limits: &AxisLimits) {
        *self = Self {
            pos: target.clamp(limits.min, limits.max),
            ..Self::default()
        };
    }

    fn step(&mut self, target: f64, target_vel: f64, p: &GimbalParams, l: &AxisLimits, dt: f64) {
        self.pos = self.pos.clamp(l.min, l.max);
        let target = target.clamp(l.min, l.max);
        let error = target - self.pos;

        if !self.engaged && error.abs() > l.deadzone {
            self.engaged = true;
        } else if self.engaged && error.abs() <= (l.deadzone * RECENTER_FRACTION).max(0.5) {
            self.engaged = false;
            self.integral = 0.0;
        }
        let effective = if self.engaged { error } else { 0.0 };

        self.integral = if p.ki > 0.0 {
            let windup = l.vmax / p.ki;
            (self.integral + effective * dt).clamp(-windup, windup)
        } else {
            0.0
        };
        let derivative = if dt > 0.0 {
            (effective - self.prev_error) / dt
        } else {
            0.0
        };
        self.prev_error = effective;

        let mut desired = p.kp * effective + p.ki * self.integral + p.kd * derivative;
        if self.engaged {
            desired += p.feedforward * target_vel;
        }
        // Never ask for more speed than can be shed before reaching the target.
        let braking = (2.0 * l.amax * error.abs()).sqrt();
        let toward_target = desired * error > 0.0;
        let cap = if toward_target {
            l.vmax.min(braking)
        } else {
            l.vmax
        };
        let desired = desired.clamp(-cap, cap);

        let max_dv = l.amax * dt;
        self.vel += (desired - self.vel).clamp(-max_dv, max_dv);
        self.pos += self.vel * dt;
        if self.pos <= l.min {
            self.pos = l.min;
            self.vel = self.vel.max(0.0);
        } else if self.pos >= l.max {
            self.pos = l.max;
            self.vel = self.vel.min(0.0);
        }
    }
}

/// The virtual gimbal driving the Green viewport.
#[derive(Debug, Clone)]
pub struct VirtualGimbal {
    params: GimbalParams,
    x: Axis,
    y: Axis,
    initialized: bool,
}

impl VirtualGimbal {
    pub fn new(params: GimbalParams) -> Self {
        Self {
            params: params.sanitized(),
            x: Axis::default(),
            y: Axis::default(),
            initialized: false,
        }
    }

    pub fn params(&self) -> &GimbalParams {
        &self.params
    }

    /// Applies new physics without moving the viewport.
    pub fn set_params(&mut self, params: GimbalParams) {
        self.params = params.sanitized();
    }

    /// Forgets the current position; the next update snaps.
    pub fn reset(&mut self) {
        self.initialized = false;
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    /// Current pan velocity in px/s.
    pub fn velocity(&self) -> (f64, f64) {
        (self.x.vel, self.y.vel)
    }

    /// Jumps straight to `aim` (first frame, hard scene cut).
    pub fn snap(&mut self, geometry: &ViewportGeometry, aim: AimPoint) -> RectF {
        let aim = if aim.is_finite() {
            aim
        } else {
            centre_aim(geometry)
        };
        let (lx, ly) = self.limits(geometry, false);
        self.x.snap(aim.x, &lx);
        self.y.snap(self.vertical_target(geometry, aim.y), &ly);
        self.initialized = true;
        self.viewport(geometry)
    }

    /// Advances the simulation by `dt` seconds toward `aim` and returns the viewport.
    pub fn update(&mut self, geometry: &ViewportGeometry, aim: AimPoint, dt: f64) -> RectF {
        if !self.initialized {
            return self.snap(geometry, aim);
        }
        let aim = if aim.is_finite() {
            aim
        } else {
            centre_aim(geometry)
        };
        let dt = if dt.is_finite() {
            dt.clamp(0.0, MAX_DT)
        } else {
            0.0
        };
        let (lx, ly) = self.limits(geometry, aim.glide);
        let params = self.params;
        self.x.step(aim.x, aim.vx, &params, &lx, dt);
        if geometry.is_width_limited() {
            let target_y = self.vertical_target(geometry, aim.y);
            self.y.step(target_y, aim.vy, &params, &ly, dt);
        } else {
            self.y.snap(ly.min, &ly);
        }
        self.viewport(geometry)
    }

    /// The viewport for the current state.
    pub fn viewport(&self, geometry: &ViewportGeometry) -> RectF {
        geometry.viewport_centered_at(self.x.pos, self.y.pos)
    }

    fn vertical_target(&self, geometry: &ViewportGeometry, aim_y: f64) -> f64 {
        aim_y - self.params.headroom * geometry.crop_h()
    }

    fn limits(&self, geometry: &ViewportGeometry, glide: bool) -> (AxisLimits, AxisLimits) {
        let scale = if glide {
            self.params.fallback_speed
        } else {
            1.0
        };
        let canvas_w = f64::from(geometry.canvas.width);
        let vmax = self.params.max_speed * canvas_w * scale;
        let amax = self.params.max_accel * canvas_w * scale.sqrt();
        let deadzone = self.params.deadzone * geometry.crop_w();
        let (x_min, x_max) = geometry.center_rail_x();
        let (y_min, y_max) = geometry.center_rail_y();
        (
            AxisLimits {
                min: x_min,
                max: x_max,
                vmax,
                amax,
                deadzone,
            },
            AxisLimits {
                min: y_min,
                max: y_max,
                vmax,
                amax,
                deadzone,
            },
        )
    }
}

fn centre_aim(geometry: &ViewportGeometry) -> AimPoint {
    let c = geometry.red_center();
    AimPoint::glide_to(c.x, c.y)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{AspectRatio, NormRect, Size};

    const DT: f64 = 1.0 / 60.0;

    fn geometry() -> ViewportGeometry {
        ViewportGeometry::resolve(
            Size::new(1920, 1080),
            NormRect::FULL,
            AspectRatio::Portrait9x16,
        )
        .unwrap()
    }

    fn centre_x(g: &VirtualGimbal, geom: &ViewportGeometry) -> f64 {
        g.viewport(geom).center().x
    }

    #[test]
    fn first_update_snaps_to_the_aim() {
        let geom = geometry();
        let mut g = VirtualGimbal::new(GimbalParams::default());
        let vp = g.update(&geom, AimPoint::at(1200.0, 540.0), DT);
        assert!((vp.center().x - 1200.0).abs() < 1e-9);
        assert_eq!(vp.w, 608.0);
        assert_eq!(vp.h, 1080.0);
    }

    #[test]
    fn converges_without_overshoot_and_within_limits() {
        let geom = geometry();
        let params = GimbalParams::default();
        let mut g = VirtualGimbal::new(params);
        g.snap(&geom, AimPoint::at(400.0, 540.0));
        let target = 1500.0;
        let vmax = params.max_speed * 1920.0;
        let amax = params.max_accel * 1920.0;
        let mut prev_vel = 0.0;
        for _ in 0..(60 * 6) {
            let vp = g.update(&geom, AimPoint::at(target, 540.0), DT);
            let (vel, _) = g.velocity();
            // Discrete integration may land a fraction of a pixel past the braking curve.
            assert!(
                vp.center().x <= target + 0.5,
                "overshoot to {}",
                vp.center().x
            );
            assert!(vel.abs() <= vmax + 1e-6, "speed {vel} above {vmax}");
            assert!(
                (vel - prev_vel).abs() <= amax * DT + 1e-6,
                "acceleration too high"
            );
            prev_vel = vel;
        }
        let dz = params.deadzone * 608.0;
        assert!((centre_x(&g, &geom) - target).abs() <= dz * RECENTER_FRACTION + 0.5);
    }

    #[test]
    fn jitter_inside_the_dead_zone_is_ignored() {
        let geom = geometry();
        let mut g = VirtualGimbal::new(GimbalParams::default());
        g.snap(&geom, AimPoint::at(960.0, 540.0));
        let amplitude = GimbalParams::default().deadzone * 608.0 * 0.8;
        for i in 0..600 {
            let jitter = if i % 2 == 0 { amplitude } else { -amplitude };
            g.update(&geom, AimPoint::at(960.0 + jitter, 540.0), DT);
        }
        assert!((centre_x(&g, &geom) - 960.0).abs() < 1e-9);
    }

    #[test]
    fn engaged_axis_recentres_the_subject() {
        let geom = geometry();
        let params = GimbalParams {
            deadzone: 0.1,
            ..GimbalParams::default()
        };
        let mut g = VirtualGimbal::new(params);
        g.snap(&geom, AimPoint::at(900.0, 540.0));
        for _ in 0..(60 * 4) {
            g.update(&geom, AimPoint::at(1000.0, 540.0), DT);
        }
        // 100 px offset exceeds the 60.8 px dead zone; the gimbal re-centres to within 20%.
        assert!((centre_x(&g, &geom) - 1000.0).abs() <= 60.8 * RECENTER_FRACTION + 0.5);
    }

    #[test]
    fn viewport_never_leaves_the_red_zone() {
        let zone = NormRect::new(0.2, 0.0, 0.6, 1.0).unwrap();
        let geom =
            ViewportGeometry::resolve(Size::new(1920, 1080), zone, AspectRatio::Portrait9x16)
                .unwrap();
        let mut g = VirtualGimbal::new(GimbalParams::default());
        g.snap(&geom, AimPoint::at(960.0, 540.0));
        for aim in [-5000.0, 50_000.0, f64::NAN, 0.0] {
            for _ in 0..240 {
                let vp = g.update(&geom, AimPoint::at(aim, 540.0), DT);
                assert!(vp.x >= geom.rail_x.0 - 1e-9 && vp.x <= geom.rail_x.1 + 1e-9);
            }
        }
    }

    #[test]
    fn hard_snap_jumps_immediately() {
        let geom = geometry();
        let mut g = VirtualGimbal::new(GimbalParams::default());
        g.snap(&geom, AimPoint::at(400.0, 540.0));
        g.update(&geom, AimPoint::at(1600.0, 540.0), DT);
        let vp = g.snap(&geom, AimPoint::at(1600.0, 540.0));
        assert!((vp.center().x - 1600.0).abs() < 1e-9);
        assert_eq!(g.velocity().0, 0.0);
    }

    #[test]
    fn motion_is_frame_rate_independent() {
        let geom = geometry();
        let run = |fps: f64| {
            let mut g = VirtualGimbal::new(GimbalParams::default());
            g.snap(&geom, AimPoint::at(400.0, 540.0));
            let steps = (fps * 1.0).round() as usize;
            for _ in 0..steps {
                g.update(&geom, AimPoint::at(1400.0, 540.0), 1.0 / fps);
            }
            centre_x(&g, &geom)
        };
        let (slow, fast) = (run(30.0), run(120.0));
        // A 1000 px move: allow a few percent of integration error between 30 and 120 fps.
        assert!(
            (slow - fast).abs() < 40.0,
            "30 fps → {slow}, 120 fps → {fast}"
        );
    }

    #[test]
    fn feedforward_reduces_lag_on_moving_subjects() {
        let geom = geometry();
        let lag = |feedforward: f64| {
            let params = GimbalParams {
                feedforward,
                deadzone: 0.02,
                ..GimbalParams::default()
            };
            let mut g = VirtualGimbal::new(params);
            g.snap(&geom, AimPoint::at(400.0, 540.0));
            let speed = 200.0;
            let mut x = 400.0;
            for _ in 0..(60 * 4) {
                x += speed * DT;
                g.update(
                    &geom,
                    AimPoint {
                        vx: speed,
                        ..AimPoint::at(x, 540.0)
                    },
                    DT,
                );
            }
            x - centre_x(&g, &geom)
        };
        assert!(
            lag(0.9) < lag(0.0) * 0.5,
            "ff {} vs none {}",
            lag(0.9),
            lag(0.0)
        );
    }

    #[test]
    fn fallback_glides_are_slower() {
        let geom = geometry();
        let travelled = |glide: bool| {
            let mut g = VirtualGimbal::new(GimbalParams::default());
            g.snap(&geom, AimPoint::at(400.0, 540.0));
            let aim = AimPoint {
                glide,
                ..AimPoint::at(1500.0, 540.0)
            };
            for _ in 0..30 {
                g.update(&geom, aim, DT);
            }
            centre_x(&g, &geom) - 400.0
        };
        assert!(travelled(true) < travelled(false));
    }

    #[test]
    fn vertical_axis_moves_only_with_slack() {
        let full = geometry();
        let mut g = VirtualGimbal::new(GimbalParams::default());
        g.snap(&full, AimPoint::at(960.0, 100.0));
        assert_eq!(g.update(&full, AimPoint::at(960.0, 900.0), DT).y, 0.0);

        let narrow = ViewportGeometry::resolve(
            Size::new(1920, 1080),
            NormRect::new(0.4, 0.0, 0.2, 1.0).unwrap(),
            AspectRatio::Portrait9x16,
        )
        .unwrap();
        let mut g = VirtualGimbal::new(GimbalParams::default());
        let top = g.snap(&narrow, AimPoint::at(960.0, 200.0)).y;
        let bottom = g.snap(&narrow, AimPoint::at(960.0, 1000.0)).y;
        assert!(bottom > top);
        assert!(bottom <= narrow.rail_y.1);
    }

    #[test]
    fn alpha_and_kp_round_trip() {
        for alpha in [0.05, 0.15, 0.5, 0.9] {
            let kp = GimbalParams::kp_from_alpha(alpha, ALPHA_REFERENCE_FPS);
            let back = GimbalParams::alpha_from_kp(kp, ALPHA_REFERENCE_FPS);
            assert!((alpha - back).abs() < 1e-9);
        }
    }

    #[test]
    fn sanitize_repairs_out_of_range_values() {
        let p = GimbalParams {
            deadzone: 3.0,
            kp: f64::NAN,
            max_speed: -1.0,
            ..GimbalParams::default()
        }
        .sanitized();
        assert_eq!(p.deadzone, 0.45);
        assert_eq!(p.kp, GimbalParams::default().kp);
        assert_eq!(p.max_speed, 0.01);
    }

    #[test]
    fn extrapolation_uses_velocity() {
        let aim = AimPoint {
            vx: 100.0,
            vy: -50.0,
            ..AimPoint::at(10.0, 20.0)
        };
        let ahead = aim.extrapolated(0.5);
        assert_eq!((ahead.x, ahead.y), (60.0, -5.0));
        assert_eq!(aim.extrapolated(-1.0), aim);
    }
}

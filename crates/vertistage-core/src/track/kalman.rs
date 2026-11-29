//! Constant-velocity Kalman filter over `(cx, cy, aspect, height)`, as used by SORT/ByteTrack.
//! One step corresponds to one analysed frame; noise scales with the box height.

use crate::detect::BBox;

const STD_WEIGHT_POSITION: f64 = 1.0 / 20.0;
const STD_WEIGHT_VELOCITY: f64 = 1.0 / 160.0;

type Vec8 = [f64; 8];
type Mat8 = [[f64; 8]; 8];
type Mat4 = [[f64; 4]; 4];

/// Kalman state of one tracked box.
#[derive(Debug, Clone, PartialEq)]
pub struct KalmanBoxFilter {
    mean: Vec8,
    covariance: Mat8,
}

fn measurement(b: &BBox) -> [f64; 4] {
    let (cx, cy) = b.center();
    let h = f64::from(b.height()).max(1e-3);
    [f64::from(cx), f64::from(cy), f64::from(b.width()) / h, h]
}

fn diag8(std: Vec8) -> Mat8 {
    let mut m = [[0.0; 8]; 8];
    for (i, s) in std.iter().enumerate() {
        m[i][i] = s * s;
    }
    m
}

impl KalmanBoxFilter {
    /// Starts a track at a detection with zero velocity.
    pub fn new(b: &BBox) -> Self {
        let z = measurement(b);
        let h = z[3];
        let (p, v) = (
            2.0 * STD_WEIGHT_POSITION * h,
            10.0 * STD_WEIGHT_VELOCITY * h,
        );
        Self {
            mean: [z[0], z[1], z[2], z[3], 0.0, 0.0, 0.0, 0.0],
            covariance: diag8([p, p, 1e-2, p, v, v, 1e-5, v]),
        }
    }

    /// Current box estimate.
    pub fn bbox(&self) -> BBox {
        let [cx, cy, a, h, ..] = self.mean;
        let h = h.max(1e-3);
        BBox::from_center(cx as f32, cy as f32, (a * h) as f32, h as f32)
    }

    /// Velocity of the box centre in pixels per step.
    pub fn velocity(&self) -> (f64, f64) {
        (self.mean[4], self.mean[5])
    }

    /// Stops the height from drifting while the track is not being observed.
    pub fn freeze_height_velocity(&mut self) {
        self.mean[7] = 0.0;
    }

    /// Advances one step: `x = F x`, `P = F P Fᵀ + Q`.
    pub fn predict(&mut self) {
        let h = self.mean[3].max(1e-3);
        let (p, v) = (STD_WEIGHT_POSITION * h, STD_WEIGHT_VELOCITY * h);
        for i in 0..4 {
            self.mean[i] += self.mean[i + 4];
        }
        // F = I + E with E[i][i+4] = 1, so F P Fᵀ = P + E P + P Eᵀ + E P Eᵀ.
        let old = self.covariance;
        let mut next = old;
        for (r, row) in next.iter_mut().enumerate() {
            for (c, cell) in row.iter_mut().enumerate() {
                let ep = if r < 4 { old[r + 4][c] } else { 0.0 };
                let pe = if c < 4 { old[r][c + 4] } else { 0.0 };
                let epe = if r < 4 && c < 4 {
                    old[r + 4][c + 4]
                } else {
                    0.0
                };
                *cell += ep + pe + epe;
            }
        }
        let q = diag8([p, p, 1e-2, p, v, v, 1e-5, v]);
        for (row, q_row) in next.iter_mut().zip(q.iter()) {
            for (cell, q) in row.iter_mut().zip(q_row.iter()) {
                *cell += q;
            }
        }
        self.covariance = next;
    }

    /// Corrects the state with a detection. Returns `false` (state unchanged) when the
    /// innovation covariance is singular.
    pub fn update(&mut self, b: &BBox) -> bool {
        let z = measurement(b);
        let h = self.mean[3].max(1e-3);
        let r = [
            STD_WEIGHT_POSITION * h,
            STD_WEIGHT_POSITION * h,
            1e-1,
            STD_WEIGHT_POSITION * h,
        ];

        // S = H P Hᵀ + R  (top-left 4×4 block of P plus measurement noise).
        let mut s: Mat4 = [[0.0; 4]; 4];
        for i in 0..4 {
            for j in 0..4 {
                s[i][j] = self.covariance[i][j];
            }
            s[i][i] += r[i] * r[i];
        }
        let Some(s_inv) = invert4(&s) else {
            return false;
        };

        // K = P Hᵀ S⁻¹  (8×4).
        let mut k = [[0.0; 4]; 8];
        for (i, k_row) in k.iter_mut().enumerate() {
            for (j, cell) in k_row.iter_mut().enumerate() {
                *cell = (0..4).map(|m| self.covariance[i][m] * s_inv[m][j]).sum();
            }
        }
        let innovation: [f64; 4] = std::array::from_fn(|i| z[i] - self.mean[i]);
        for (i, k_row) in k.iter().enumerate() {
            self.mean[i] += (0..4).map(|j| k_row[j] * innovation[j]).sum::<f64>();
        }
        // P = P − K S Kᵀ.
        let mut ks = [[0.0; 4]; 8];
        for (i, ks_row) in ks.iter_mut().enumerate() {
            for (j, cell) in ks_row.iter_mut().enumerate() {
                *cell = (0..4).map(|m| k[i][m] * s[m][j]).sum();
            }
        }
        for i in 0..8 {
            for j in 0..8 {
                self.covariance[i][j] -= (0..4).map(|m| ks[i][m] * k[j][m]).sum::<f64>();
            }
        }
        true
    }
}

/// Gauss–Jordan inverse with partial pivoting; `None` for (near-)singular matrices.
fn invert4(m: &Mat4) -> Option<Mat4> {
    let mut a = *m;
    let mut inv: Mat4 =
        std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 1.0 } else { 0.0 }));
    for col in 0..4 {
        let pivot = (col..4).max_by(|&x, &y| a[x][col].abs().total_cmp(&a[y][col].abs()))?;
        if a[pivot][col].abs() < 1e-12 || !a[pivot][col].is_finite() {
            return None;
        }
        a.swap(col, pivot);
        inv.swap(col, pivot);
        let d = a[col][col];
        for j in 0..4 {
            a[col][j] /= d;
            inv[col][j] /= d;
        }
        for row in 0..4 {
            if row != col {
                let f = a[row][col];
                for j in 0..4 {
                    a[row][j] -= f * a[col][j];
                    inv[row][j] -= f * inv[col][j];
                }
            }
        }
    }
    Some(inv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_constant_velocity() {
        let mut kf = KalmanBoxFilter::new(&BBox::from_center(100.0, 200.0, 50.0, 150.0));
        for step in 1..=30 {
            kf.predict();
            let x = 100.0 + 10.0 * step as f32;
            assert!(kf.update(&BBox::from_center(x, 200.0, 50.0, 150.0)));
        }
        let (vx, vy) = kf.velocity();
        assert!((vx - 10.0).abs() < 0.5, "vx {vx}");
        assert!(vy.abs() < 0.5);
        kf.predict();
        let (cx, _) = kf.bbox().center();
        assert!((cx - 410.0).abs() < 3.0, "predicted {cx}");
    }

    #[test]
    fn smooths_noisy_measurements() {
        let mut kf = KalmanBoxFilter::new(&BBox::from_center(500.0, 300.0, 60.0, 180.0));
        let noise = [6.0f32, -5.0, 4.0, -7.0, 5.0, -4.0, 3.0, -6.0];
        let (mut raw, mut filtered) = (0.0f32, 0.0f32);
        for i in 0..80 {
            kf.predict();
            let n = noise[i % noise.len()];
            kf.update(&BBox::from_center(500.0 + n, 300.0, 60.0, 180.0));
            if i >= 16 {
                raw += n.abs();
                filtered += (kf.bbox().center().0 - 500.0).abs();
            }
        }
        assert!(filtered < raw * 0.8, "filtered {filtered} vs raw {raw}");
    }

    #[test]
    fn box_round_trips_through_the_state() {
        let b = BBox::new(10.0, 20.0, 70.0, 200.0);
        let kf = KalmanBoxFilter::new(&b);
        let back = kf.bbox();
        assert!((back.x1 - b.x1).abs() < 1e-3 && (back.y2 - b.y2).abs() < 1e-3);
    }

    #[test]
    fn inverse_of_identity_and_singular_matrix() {
        let id: Mat4 =
            std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 2.0 } else { 0.0 }));
        let inv = invert4(&id).unwrap();
        assert!((inv[2][2] - 0.5).abs() < 1e-12);
        assert!(invert4(&[[1.0; 4]; 4]).is_none());
    }
}

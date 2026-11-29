//! Minimum-cost bipartite assignment (Hungarian algorithm with potentials, O(n²·m)).

/// Cost assigned to forbidden pairs; large enough to never beat a valid pair.
const FORBIDDEN: f64 = 1e9;

/// Solves the assignment problem for a row-major `rows × cols` cost matrix and returns the
/// matched `(row, col)` pairs whose cost does not exceed `max_cost`. Non-finite costs and costs
/// above `max_cost` are treated as forbidden, so they never displace a valid match.
pub fn assign(costs: &[f64], rows: usize, cols: usize, max_cost: f64) -> Vec<(usize, usize)> {
    if rows == 0 || cols == 0 || costs.len() < rows * cols {
        return Vec::new();
    }
    let sanitized: Vec<f64> = costs[..rows * cols]
        .iter()
        .map(|&c| {
            if c.is_finite() && c <= max_cost {
                c
            } else {
                FORBIDDEN
            }
        })
        .collect();
    let pairs = if rows <= cols {
        hungarian(&sanitized, rows, cols)
    } else {
        // The solver needs rows <= cols: solve the transpose and swap the pairs back.
        let transposed: Vec<f64> = (0..cols)
            .flat_map(|c| (0..rows).map(move |r| (r, c)))
            .map(|(r, c)| sanitized[r * cols + c])
            .collect();
        hungarian(&transposed, cols, rows)
            .into_iter()
            .map(|(c, r)| (r, c))
            .collect()
    };
    pairs
        .into_iter()
        .filter(|&(r, c)| sanitized[r * cols + c] < FORBIDDEN)
        .collect()
}

/// Classic e-maxx Hungarian algorithm; requires `n <= m`. Returns `(row, col)` for every row.
fn hungarian(a: &[f64], n: usize, m: usize) -> Vec<(usize, usize)> {
    let cost = |i: usize, j: usize| a[(i - 1) * m + (j - 1)];
    let mut u = vec![0.0; n + 1];
    let mut v = vec![0.0; m + 1];
    let mut p = vec![0usize; m + 1];
    let mut way = vec![0usize; m + 1];
    for i in 1..=n {
        p[0] = i;
        let mut j0 = 0usize;
        let mut minv = vec![f64::INFINITY; m + 1];
        let mut used = vec![false; m + 1];
        loop {
            used[j0] = true;
            let i0 = p[j0];
            let mut delta = f64::INFINITY;
            let mut j1 = 0usize;
            for j in 1..=m {
                if !used[j] {
                    let cur = cost(i0, j) - u[i0] - v[j];
                    if cur < minv[j] {
                        minv[j] = cur;
                        way[j] = j0;
                    }
                    if minv[j] < delta {
                        delta = minv[j];
                        j1 = j;
                    }
                }
            }
            for j in 0..=m {
                if used[j] {
                    u[p[j]] += delta;
                    v[j] -= delta;
                } else {
                    minv[j] -= delta;
                }
            }
            j0 = j1;
            if p[j0] == 0 {
                break;
            }
        }
        loop {
            let j1 = way[j0];
            p[j0] = p[j1];
            j0 = j1;
            if j0 == 0 {
                break;
            }
        }
    }
    (1..=m)
        .filter(|&j| p[j] != 0)
        .map(|j| (p[j] - 1, j - 1))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(costs: &[f64], cols: usize, pairs: &[(usize, usize)]) -> f64 {
        pairs.iter().map(|&(r, c)| costs[r * cols + c]).sum()
    }

    #[test]
    fn finds_the_optimal_square_assignment() {
        let costs = [4.0, 1.0, 3.0, 2.0, 0.0, 5.0, 3.0, 2.0, 2.0];
        let mut pairs = assign(&costs, 3, 3, f64::INFINITY);
        pairs.sort_unstable();
        assert_eq!(pairs, vec![(0, 1), (1, 0), (2, 2)]);
        assert_eq!(total(&costs, 3, &pairs), 5.0);
    }

    #[test]
    fn handles_rectangular_matrices_both_ways() {
        // 2 rows × 3 cols.
        let wide = [0.9, 0.1, 0.5, 0.2, 0.8, 0.7];
        let mut pairs = assign(&wide, 2, 3, 1.0);
        pairs.sort_unstable();
        assert_eq!(pairs, vec![(0, 1), (1, 0)]);
        // 3 rows × 2 cols.
        let tall = [0.9, 0.2, 0.1, 0.8, 0.5, 0.7];
        let mut pairs = assign(&tall, 3, 2, 1.0);
        pairs.sort_unstable();
        assert_eq!(pairs, vec![(0, 1), (1, 0)]);
    }

    #[test]
    fn forbidden_pairs_are_never_matched() {
        // Row 1 can only take column 0; a greedy choice for row 0 would block it.
        let costs = [0.1, 0.3, 0.2, f64::NAN];
        let mut pairs = assign(&costs, 2, 2, 0.5);
        pairs.sort_unstable();
        assert_eq!(pairs, vec![(0, 1), (1, 0)]);
        assert!(assign(&[0.9, 0.95], 1, 2, 0.5).is_empty());
        assert!(assign(&[], 0, 3, 1.0).is_empty());
    }
}

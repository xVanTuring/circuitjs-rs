//! Dense linear algebra for modified nodal analysis.
//!
//! This is the original hand-written Crout LU factorisation with partial
//! pivoting, ported verbatim. It has to be: the simulator's numerical results
//! depend on its exact pivoting tie-breaking and its tolerance for a zero
//! pivot, so swapping in a generic linear-algebra crate would change answers.

/// A dense square matrix in row-major order.
#[derive(Clone, Debug, PartialEq)]
pub struct Matrix {
    n: usize,
    a: Vec<f64>,
}

impl Matrix {
    pub fn new(n: usize) -> Self {
        Matrix {
            n,
            a: vec![0.0; n * n],
        }
    }

    pub fn from_flat(n: usize, a: Vec<f64>) -> Self {
        debug_assert_eq!(a.len(), n * n);
        Matrix { n, a }
    }

    #[inline]
    pub fn size(&self) -> usize {
        self.n
    }

    #[inline]
    pub fn as_flat(&self) -> &[f64] {
        &self.a
    }

    #[inline]
    pub fn as_flat_mut(&mut self) -> &mut [f64] {
        &mut self.a
    }

    /// Overwrite the contents from a flat buffer of the same size.
    pub fn copy_from_flat(&mut self, src: &[f64], n: usize) {
        if n != self.n {
            self.n = n;
            self.a.resize(n * n, 0.0);
        }
        let len = (n * n).min(src.len());
        self.a[..len].copy_from_slice(&src[..len]);
    }

    /// Port of `CirSim.lu_factor`.
    ///
    /// Two behaviours are load-bearing and intentionally preserved:
    /// the pivot scan uses `>=` so ties select the *last* candidate row, and a
    /// zero pivot is replaced with `1e-18` rather than failing.
    pub fn lu_factor(&mut self, ipvt: &mut Vec<i32>) -> bool {
        let n = self.n;
        ipvt.clear();
        ipvt.resize(n, 0);

        // A row of all zeros means the system is singular.
        for i in 0..n {
            let mut row_all_zeros = true;
            for j in 0..n {
                if self[(i, j)] != 0.0 {
                    row_all_zeros = false;
                    break;
                }
            }
            if row_all_zeros {
                return false;
            }
        }

        for j in 0..n {
            // upper triangular elements for this column
            for i in 0..j {
                let mut q = self[(i, j)];
                for k in 0..i {
                    q -= self[(i, k)] * self[(k, j)];
                }
                self[(i, j)] = q;
            }

            // lower triangular elements for this column
            let mut largest = 0.0f64;
            let mut largest_row: i64 = -1;
            for i in j..n {
                let mut q = self[(i, j)];
                for k in 0..j {
                    q -= self[(i, k)] * self[(k, j)];
                }
                self[(i, j)] = q;
                let x = q.abs();
                if x >= largest {
                    largest = x;
                    largest_row = i as i64;
                }
            }

            // pivoting
            let lr = largest_row.max(0) as usize;
            if j != lr {
                for k in 0..n {
                    let x = self[(lr, k)];
                    self[(lr, k)] = self[(j, k)];
                    self[(j, k)] = x;
                }
            }
            ipvt[j] = largest_row as i32;

            // avoid zeros
            if self[(j, j)] == 0.0 {
                self[(j, j)] = 1e-18;
            }

            if j != n.saturating_sub(1) {
                let mult = 1.0 / self[(j, j)];
                for i in (j + 1)..n {
                    self[(i, j)] *= mult;
                }
            }
        }
        true
    }

    /// Port of `CirSim.lu_solve`. `b` is overwritten with the solution.
    ///
    /// The leading "find first nonzero b element" loop is unusual but
    /// deliberate in the original — it shifts how pivots are applied — so it is
    /// reproduced rather than replaced with a textbook triangular solve.
    pub fn lu_solve(&self, ipvt: &[i32], b: &mut [f64]) {
        let n = self.n;
        if n == 0 {
            return;
        }
        let mut i = 0usize;
        while i < n {
            let row = ipvt[i] as usize;
            let swap = b[row];
            b.swap(row, i);
            if swap != 0.0 {
                break;
            }
            i += 1;
        }
        let bi = i;
        i += 1;
        while i < n {
            let row = ipvt[i] as usize;
            let mut tot = b[row];
            b[row] = b[i];
            for j in bi..i {
                tot -= self[(i, j)] * b[j];
            }
            b[i] = tot;
            i += 1;
        }
        for i in (0..n).rev() {
            let mut tot = b[i];
            for j in (i + 1)..n {
                tot -= self[(i, j)] * b[j];
            }
            b[i] = tot / self[(i, i)];
        }
    }
}

impl std::ops::Index<(usize, usize)> for Matrix {
    type Output = f64;
    #[inline]
    fn index(&self, (i, j): (usize, usize)) -> &f64 {
        &self.a[i * self.n + j]
    }
}

impl std::ops::IndexMut<(usize, usize)> for Matrix {
    #[inline]
    fn index_mut(&mut self, (i, j): (usize, usize)) -> &mut f64 {
        &mut self.a[i * self.n + j]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solves_a_simple_system() {
        // [[2,1],[1,3]] x = [3,5]  =>  x = [0.8, 1.4]
        let mut m = Matrix::from_flat(2, vec![2.0, 1.0, 1.0, 3.0]);
        let mut piv = Vec::new();
        assert!(m.lu_factor(&mut piv));
        let mut b = vec![3.0, 5.0];
        m.lu_solve(&piv, &mut b);
        assert!((b[0] - 0.8).abs() < 1e-12, "{b:?}");
        assert!((b[1] - 1.4).abs() < 1e-12, "{b:?}");
    }

    #[test]
    fn detects_a_zero_row() {
        let mut m = Matrix::from_flat(2, vec![1.0, 2.0, 0.0, 0.0]);
        let mut piv = Vec::new();
        assert!(!m.lu_factor(&mut piv));
    }

    #[test]
    fn zero_pivot_is_replaced_not_rejected() {
        // Java substitutes 1e-18 and carries on.
        let mut m = Matrix::from_flat(2, vec![0.0, 1.0, 1.0, 0.0]);
        let mut piv = Vec::new();
        assert!(m.lu_factor(&mut piv));
    }

    #[test]
    fn identity_solves_to_identity() {
        let mut m = Matrix::from_flat(3, vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]);
        let mut piv = Vec::new();
        assert!(m.lu_factor(&mut piv));
        let mut b = vec![1.0, 2.0, 3.0];
        m.lu_solve(&piv, &mut b);
        assert!((b[0] - 1.0).abs() < 1e-12);
        assert!((b[1] - 2.0).abs() < 1e-12);
        assert!((b[2] - 3.0).abs() < 1e-12);
    }
}

#[cfg(all(feature = "vnni", target_arch = "x86_64"))]
#[allow(unsafe_code)]
mod vnni;

#[cfg(all(feature = "sdot", target_arch = "aarch64"))]
#[allow(unsafe_code)]
mod sdot;

use anyhow::{Result, ensure};
use half::f16;
use safetensors::{Dtype, SafeTensors};

pub(crate) const GROUP: usize = 64;

pub(crate) fn floats(weights: &SafeTensors<'_>, name: &str, shape: &[usize]) -> Result<Vec<f32>> {
    let t = weights.tensor(name)?;
    ensure!(
        t.dtype() == Dtype::F16 && t.shape() == shape,
        "expected F16 {shape:?} for {name}"
    );
    let data: Vec<_> = t
        .data()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f16::from_le_bytes(*b).to_f32())
        .collect();
    ensure!(
        data.iter().all(|x| x.is_finite()),
        "non-finite values in {name}"
    );
    Ok(data)
}

/// MLX stores the first code in the least significant bits of each LE word.
#[derive(Debug)]
pub(crate) struct Matrix<'a, const BITS: usize> {
    codes: &'a [u8],
    scales: Vec<f32>,
    biases: Vec<f32>,
    pub rows: usize,
    width: usize,
}

impl<'a, const BITS: usize> Matrix<'a, BITS> {
    pub fn load(weights: &SafeTensors<'a>, name: &str, rows: usize, width: usize) -> Result<Self> {
        ensure!(
            matches!(BITS, 4 | 8) && width.is_multiple_of(GROUP),
            "unsupported layout for {name}"
        );
        let t = weights.tensor(&format!("{name}.weight"))?;
        ensure!(
            t.dtype() == Dtype::U32 && t.shape() == [rows, width / (32 / BITS)],
            "incorrect packed shape or dtype for {name}"
        );
        let shape = [rows, width / GROUP];
        Ok(Self {
            codes: t.data(),
            scales: floats(weights, &format!("{name}.scales"), &shape)?,
            biases: floats(weights, &format!("{name}.biases"), &shape)?,
            rows,
            width,
        })
    }

    fn groups(&self, row: usize) -> impl Iterator<Item = (&[u8], f32, f32)> {
        let n = self.width / GROUP;
        let bytes = GROUP * BITS / 8;
        (row * n..(row + 1) * n).map(move |g| {
            (
                &self.codes[g * bytes..(g + 1) * bytes],
                self.scales[g],
                self.biases[g],
            )
        })
    }

    pub fn dot(&self, row: usize, input: &[f32]) -> f32 {
        debug_assert_eq!(input.len(), self.width);
        let mut sums = [0.0; 8];
        for ((group, scale, bias), x) in self.groups(row).zip(input.as_chunks::<GROUP>().0) {
            // Expose independent lanes without changing the reduction order.
            for (block, values) in x.as_chunks::<8>().0.iter().enumerate() {
                let codes: [u8; 8] = if BITS == 4 {
                    let packed = &group.as_chunks::<4>().0[block];
                    std::array::from_fn(|i| (packed[i / 2] >> ((i % 2) * 4)) & 15)
                } else {
                    group.as_chunks::<8>().0[block]
                };
                for i in 0..8 {
                    sums[i] += values[i] * (f32::from(codes[i]) * scale + bias);
                }
            }
        }
        sums.iter().sum()
    }

    pub fn project(&self, input: &[f32]) -> Vec<f32> {
        (0..self.rows).map(|row| self.dot(row, input)).collect()
    }
}

impl<const BITS: usize> Matrix<'_, BITS> {
    pub fn batch(&self, inputs: &[Vec<f32>]) -> Vec<Vec<f32>> {
        #[cfg(all(feature = "vnni", target_arch = "x86_64"))]
        if let Some(out) = vnni::project(self, inputs) {
            return out;
        }
        #[cfg(all(feature = "sdot", target_arch = "aarch64"))]
        if let Some(out) = sdot::project(self, inputs) {
            return out;
        }
        // Only one unpacked row is live, even for the largest MLP projection.
        if inputs.len() == 1 {
            return vec![self.project(&inputs[0])];
        }
        let mut weights = vec![0.; self.width];
        let mut out: Vec<_> = inputs
            .iter()
            .map(|_| Vec::with_capacity(self.rows))
            .collect();
        for row in 0..self.rows {
            for ((group, scale, bias), w) in
                self.groups(row).zip(weights.as_chunks_mut::<GROUP>().0)
            {
                if BITS == 8 {
                    for (dst, &code) in w.iter_mut().zip(group) {
                        *dst = f32::from(code) * scale + bias;
                    }
                    continue;
                }
                for (packed, block) in group
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(w.as_chunks_mut::<8>().0)
                {
                    for i in 0..8 {
                        let code = (packed[i / 2] >> ((i % 2) * 4)) & 15;
                        block[i] = f32::from(code) * scale + bias;
                    }
                }
            }
            for (x, y) in inputs.iter().zip(&mut out) {
                let mut sums = [0.; 8];
                for (a, b) in x.as_chunks::<8>().0.iter().zip(weights.as_chunks::<8>().0) {
                    for i in 0..8 {
                        sums[i] += a[i] * b[i];
                    }
                }
                y.push(sums.iter().sum());
            }
        }
        out
    }
}
impl Matrix<'_, 8> {
    pub fn row(&self, row: usize) -> Vec<f32> {
        let mut result = Vec::with_capacity(self.width);
        for (group, scale, bias) in self.groups(row) {
            result.extend(group.iter().map(|&code| f32::from(code) * scale + bias));
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn low_nibble_first_and_affine_per_group() {
        let m = Matrix::<4> {
            codes: &[0xf1; 64],
            scales: vec![2., -1.],
            biases: vec![-1., 3.],
            rows: 1,
            width: 128,
        };
        let mut x = [0.; 128];
        x[0] = 2.;
        x[1] = 1.;
        x[64] = 3.;
        x[127] = 1.;
        assert_eq!(m.project(&x), [2. + 29. + 6. - 12.]);
    }

    #[test]
    fn embedding_and_output_use_same_codes() {
        let m = Matrix::<8> {
            codes: &[255; 128],
            scales: vec![0., 0.5],
            biases: vec![0., -1.],
            rows: 2,
            width: 64,
        };
        assert_eq!(m.row(1), [126.5; 64]);
        assert_eq!(m.project(&[1.; 64]), [0., 8096.]);
    }
}

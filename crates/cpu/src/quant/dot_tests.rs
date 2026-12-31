use super::*;

#[test]
fn matches_scalar_affine_groups() {
    check::<4>();
    check::<8>();
}

fn check<const BITS: usize>() {
    let packed: Vec<_> = (0_u8..=255).map(|i| i.wrapping_mul(73)).collect();
    let matrix = Matrix::<BITS> {
        codes: &packed,
        scales: vec![0.125, -0.5, 0.25, 0.0625],
        biases: vec![0.5, -1., -0.25, 1.],
        rows: 2,
        width: 128,
    };
    let inputs: Vec<Vec<f32>> = (0_i16..10)
        .map(|row| {
            (0_i16..128)
                .map(|i| f32::from((i * row % 251 * 31) % 251 - 125) * f32::from(row) / 128.)
                .collect()
        })
        .collect();
    for count in 1..=inputs.len() {
        let Some(outputs) = project(&matrix, &inputs[..count]) else {
            return;
        };
        assert_eq!(outputs.len(), count);
        for (input, out) in inputs.iter().zip(outputs) {
            for (r, y) in out.iter().enumerate() {
                let mut expected = 0.;
                for (x, (bytes, scale, bias)) in
                    input.as_chunks::<GROUP>().0.iter().zip(matrix.groups(r))
                {
                    let peak = x.iter().map(|v| v.abs()).fold(0., f32::max);
                    for (i, v) in x.iter().enumerate() {
                        let code = if BITS == 8 {
                            bytes[i]
                        } else {
                            (bytes[i / 2] >> (4 * (i % 2))) & 15
                        };
                        let precision = if cfg!(any(
                            all(target_arch = "aarch64", feature = "sdot-residual"),
                            all(target_arch = "x86_64", feature = "vnni-residual")
                        )) {
                            128.
                        } else {
                            1.
                        };
                        let q = if peak == 0. {
                            0.
                        } else {
                            (v * (127. / peak) * precision).round_ties_even() / precision
                        };
                        expected += f32::from(code) * scale * q * (peak / 127.) + bias * v;
                    }
                }
                assert!((expected - y).abs() < 0.002, "{expected} vs {y}");
            }
        }
    }
}

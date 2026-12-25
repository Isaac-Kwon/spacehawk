//! Simulated colour blindness, to check palettes in tests.

/// Machado, Oliveira and Fernandes (2009), severity 1, for linear RGB: none,
/// protanopia, deuteranopia, tritanopia.
pub const VISION: [[[f64; 3]; 3]; 4] = [
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    [
        [0.152286, 1.052583, -0.204868],
        [0.114503, 0.786281, 0.099216],
        [-0.003882, -0.048116, 1.051998],
    ],
    [
        [0.367322, 0.860646, -0.227968],
        [0.280085, 0.672501, 0.047413],
        [-0.011820, 0.042940, 0.968881],
    ],
    [
        [1.255528, -0.076749, -0.178779],
        [-0.078411, 0.930809, 0.147602],
        [0.004733, 0.691367, 0.303900],
    ],
];

fn times(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row.iter().zip(v).map(|(a, b)| a * b).sum())
}

/// CIELAB of a colour as seen with the given kind of vision.
pub fn lab(color: [u8; 3], vision: &[[f64; 3]; 3]) -> [f64; 3] {
    let linear = color.map(|c| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    let seen = times(vision, linear).map(|c| c.clamp(0.0, 1.0));
    let xyz = times(
        &[
            [0.4124 / 0.95047, 0.3576 / 0.95047, 0.1805 / 0.95047],
            [0.2126, 0.7152, 0.0722],
            [0.0193 / 1.08883, 0.1192 / 1.08883, 0.9505 / 1.08883],
        ],
        seen,
    );
    let [x, y, z] = xyz.map(|t| {
        if t > 0.008856 {
            t.cbrt()
        } else {
            7.787 * t + 16.0 / 116.0
        }
    });
    [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
}

/// How different two colours look with the given kind of vision (CIE 1976). About 2.3 is
/// the smallest difference people notice.
pub fn distance(a: [u8; 3], b: [u8; 3], vision: &[[f64; 3]; 3]) -> f64 {
    let (p, q) = (lab(a, vision), lab(b, vision));
    let squares = p.iter().zip(q).map(|(p, q)| (p - q).powi(2));
    squares.sum::<f64>().sqrt()
}

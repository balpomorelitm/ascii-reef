//! Hand landmarks from the bundled MediaPipe models, evaluated locally by Windows ML.

use std::marker::PhantomData;
use std::rc::Rc;

use windows::core::{h, Error, Interface, Result, HSTRING};
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference};
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::AI::MachineLearning::{
    LearningModel, LearningModelBinding, LearningModelDevice, LearningModelDeviceKind, LearningModelSession,
    TensorFloat,
};

const PALM_MODEL: &[u8] = include_bytes!("../assets/hand-tracking/palm_detection_mediapipe_2023feb.onnx");
const HAND_MODEL: &[u8] = include_bytes!("../assets/hand-tracking/handpose_estimation_mediapipe_2023feb.onnx");
const PALM_SIZE: usize = 192;
const HAND_SIZE: usize = 224;
const PALM_ANCHORS: usize = 2016;
const PALM_VALUES: usize = 18;

#[derive(Clone, Copy, Debug)]
pub struct Observation {
    /// Midpoint of the thumb and index fingertips, mirrored to screen coordinates.
    pub x: f32,
    pub y: f32,
    /// Fingertip distance relative to palm size.
    pub pinch_ratio: f32,
}

struct Apartment(PhantomData<Rc<()>>);

impl Apartment {
    fn start() -> Result<Self> {
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self(PhantomData))
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

struct Model {
    session: LearningModelSession,
    size: usize,
}

impl Model {
    fn load(bytes: &[u8], size: usize, device: &LearningModelDevice) -> Result<Self> {
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
        writer.WriteBytes(bytes)?;
        if writer.StoreAsync()?.join()? as usize != bytes.len() {
            return Err(Error::new(E_FAIL, "could not load the complete hand model"));
        }
        writer.DetachStream()?;
        let reference = RandomAccessStreamReference::CreateFromStream(&stream)?;
        let model = LearningModel::LoadFromStream(&reference)?;
        Ok(Self { session: LearningModelSession::CreateFromModelOnDevice(&model, device)?, size })
    }

    fn run(&self, rgb: &[f32], coordinates: &mut [f32], confidence: &mut [f32]) -> Result<()> {
        let size = self.size as i64;
        let tensor = TensorFloat::CreateFromShapeArrayAndDataArray(&[1, size, size, 3], rgb)?;
        let binding = LearningModelBinding::CreateFromSession(&self.session)?;
        binding.Bind(h!("input_1"), &tensor)?;
        let result = self.session.Evaluate(&binding, &HSTRING::new())?;
        let outputs = result.Outputs()?;
        for (name, values) in [(h!("Identity"), coordinates), (h!("Identity_1"), confidence)] {
            let output = outputs.Lookup(name)?.cast::<TensorFloat>()?.GetAsVectorView()?;
            if output.GetMany(0, values)? as usize != values.len() {
                return Err(Error::new(E_FAIL, "the hand model returned an unexpected tensor"));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Square {
    center: [f32; 2],
    side: f32,
    right: [f32; 2],
    down: [f32; 2],
}

impl Square {
    fn point(self, x: f32, y: f32) -> [f32; 2] {
        let dx = (x - 0.5) * self.side;
        let dy = (y - 0.5) * self.side;
        [
            self.center[0] + dx * self.right[0] + dy * self.down[0],
            self.center[1] + dx * self.right[1] + dy * self.down[1],
        ]
    }

    fn sample(self, rgb: &[u8], width: usize, height: usize, output: &mut [f32], size: usize) {
        for (i, pixel) in output.chunks_mut(3).enumerate() {
            let x = (i % size) as f32 + 0.5;
            let y = (i / size) as f32 + 0.5;
            let [x, y] = self.point(x / size as f32, y / size as f32);
            if x < 0.0 || y < 0.0 || x > (width - 1) as f32 || y > (height - 1) as f32 {
                pixel.fill(0.0);
                continue;
            }
            let x0 = x as usize;
            let y0 = y as usize;
            let x1 = (x0 + 1).min(width - 1);
            let y1 = (y0 + 1).min(height - 1);
            let fx = x - x0 as f32;
            let fy = y - y0 as f32;
            for (channel, value) in pixel.iter_mut().enumerate() {
                let at = |x, y| f32::from(rgb[(y * width + x) * 3 + channel]);
                let top = at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx;
                let bottom = at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx;
                *value = (top * (1.0 - fy) + bottom * fy) / 255.0;
            }
        }
    }
}

/// MediaPipe uses two predictions per cell on the 24x24 grid and six on 12x12.
fn palm_anchor(index: usize) -> [f32; 2] {
    let (cell, grid) = if index < 1152 { (index / 2, 24) } else { ((index - 1152) / 6, 12) };
    [((cell % grid) as f32 + 0.5) / grid as f32, ((cell / grid) as f32 + 0.5) / grid as f32]
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn hand_square(frame: Square, predictions: &[f32], confidence: &[f32]) -> Option<Square> {
    // These confidence values are logits. A threshold of 0.30 is 57% confidence.
    let (index, _) =
        confidence.iter().enumerate().filter(|(_, score)| **score > 0.30).max_by(|a, b| a.1.total_cmp(b.1))?;
    let values = &predictions[index * PALM_VALUES..][..PALM_VALUES];
    if !values.iter().all(|value| value.is_finite()) {
        return None;
    }
    let anchor = palm_anchor(index);
    let points: [[f32; 2]; 7] = std::array::from_fn(|i| {
        frame.point(anchor[0] + values[4 + i * 2] / PALM_SIZE as f32, anchor[1] + values[5 + i * 2] / PALM_SIZE as f32)
    });
    let down = [points[0][0] - points[2][0], points[0][1] - points[2][1]];
    let length = down[0].hypot(down[1]);
    if length < 3.0 {
        return None;
    }
    let down = [down[0] / length, down[1] / length];
    let right = [down[1], -down[0]];
    let (mut min, mut max) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for point in points {
        let rotated = [dot(point, right), dot(point, down)];
        for axis in 0..2 {
            min[axis] = min[axis].min(rotated[axis]);
            max[axis] = max[axis].max(rotated[axis]);
        }
    }
    let height = max[1] - min[1];
    let side = 3.0 * (max[0] - min[0]).max(height);
    if side < 24.0 || side > frame.side * 3.0 {
        return None;
    }
    let x = 0.5 * (min[0] + max[0]);
    let y = 0.5 * (min[1] + max[1]) - 0.4 * height;
    Some(Square { center: [x * right[0] + y * down[0], x * right[1] + y * down[1]], side, right, down })
}

fn measure(square: Square, landmarks: &[f32; 63], width: usize, height: usize) -> Option<Observation> {
    let point = |id: usize| [landmarks[id * 3], landmarks[id * 3 + 1], landmarks[id * 3 + 2]];
    let distance = |a: [f32; 3], b: [f32; 3]| {
        // The depth output is less reliable than image coordinates. It still
        // helps distinguish fingertips which overlap at different depths.
        (a[0] - b[0]).hypot(a[1] - b[1]).hypot((a[2] - b[2]) * 0.5)
    };
    let palm_size = 0.5 * (distance(point(0), point(9)) + distance(point(5), point(17)));
    let (thumb, index) = (point(4), point(8));
    if !palm_size.is_finite() || palm_size < 8.0 || !thumb.iter().chain(index.iter()).all(|v| v.is_finite()) {
        return None;
    }
    // A fist can bring the two tips together too, but its index fingertip
    // folds back to the knuckle instead of reaching out towards the thumb.
    if distance(index, point(5)) < 0.35 * palm_size {
        return None;
    }
    let to_image = |point: [f32; 3]| square.point(point[0] / HAND_SIZE as f32, point[1] / HAND_SIZE as f32);
    let [tx, ty] = to_image(thumb);
    let [ix, iy] = to_image(index);
    let (w, h) = (width as f32, height as f32);
    if tx < 0.0 || tx >= w || ty < 0.0 || ty >= h || ix < 0.0 || ix >= w || iy < 0.0 || iy >= h {
        return None;
    }
    Some(Observation {
        x: 1.0 - (tx + ix) / w,
        y: (ty + iy) / h - 1.0,
        pinch_ratio: distance(thumb, index) / palm_size,
    })
}

pub struct Tracker {
    palm: Model,
    hand: Model,
    tensor: Vec<f32>,
    boxes: Vec<f32>,
    scores: Vec<f32>,
    _apartment: Apartment,
}

impl Tracker {
    pub fn new() -> Result<Self> {
        let apartment = Apartment::start()?;
        let device = LearningModelDevice::Create(LearningModelDeviceKind::Cpu)?;
        Ok(Self {
            palm: Model::load(PALM_MODEL, PALM_SIZE, &device)?,
            hand: Model::load(HAND_MODEL, HAND_SIZE, &device)?,
            tensor: vec![0.0; HAND_SIZE * HAND_SIZE * 3],
            boxes: vec![0.0; PALM_ANCHORS * PALM_VALUES],
            scores: vec![0.0; PALM_ANCHORS],
            _apartment: apartment,
        })
    }

    /// Analyze one tightly packed, top-down RGB image.
    pub fn observe(&mut self, rgb: &[u8], width: usize, height: usize) -> Result<Option<Observation>> {
        if width == 0 || height == 0 || width.checked_mul(height).and_then(|v| v.checked_mul(3)) != Some(rgb.len()) {
            return Ok(None);
        }
        let frame = Square {
            center: [(width as f32 - 1.0) / 2.0, (height as f32 - 1.0) / 2.0],
            side: width.max(height) as f32,
            right: [1.0, 0.0],
            down: [0.0, 1.0],
        };
        let palm_tensor = &mut self.tensor[..PALM_SIZE * PALM_SIZE * 3];
        frame.sample(rgb, width, height, palm_tensor, PALM_SIZE);
        self.palm.run(palm_tensor, &mut self.boxes, &mut self.scores)?;
        let Some(crop) = hand_square(frame, &self.boxes, &self.scores) else { return Ok(None) };
        crop.sample(rgb, width, height, &mut self.tensor, HAND_SIZE);
        let (mut landmarks, mut confidence) = ([0.0; 63], [0.0]);
        self.hand.run(&self.tensor, &mut landmarks, &mut confidence)?;
        Ok((confidence[0] >= 0.75).then(|| measure(crop, &landmarks, width, height)).flatten())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchors_follow_the_two_model_grids() {
        assert_eq!(palm_anchor(0), palm_anchor(1));
        assert_eq!(palm_anchor(2), [1.5 / 24.0, 0.5 / 24.0]);
        assert_eq!(palm_anchor(1152), [0.5 / 12.0; 2]);
        assert_eq!(palm_anchor(2015), [11.5 / 12.0; 2]);
    }

    #[test]
    fn pinch_distance_is_relative_to_the_palm_and_position_is_mirrored() {
        let crop = Square { center: [100.0, 65.0], side: 100.0, right: [1.0, 0.0], down: [0.0, 1.0] };
        let mut points = [0.0; 63];
        for (id, point) in [
            (0, [100.0, 180.0]),
            (5, [64.0, 115.0]),
            (9, [100.0, 110.0]),
            (17, [134.0, 115.0]),
            (4, [99.0, 65.0]),
            (8, [105.0, 65.0]),
        ] {
            points[id * 3..id * 3 + 2].copy_from_slice(&point);
        }
        let pinched = measure(crop, &points, 320, 180).unwrap();
        assert!(pinched.x > 0.35 && pinched.y < -0.4);
        assert!(pinched.pinch_ratio < 0.1);
        points[8 * 3] = 140.0;
        assert!(measure(crop, &points, 320, 180).unwrap().pinch_ratio > 0.55);
        points[4 * 3..4 * 3 + 2].copy_from_slice(&[65.0, 120.0]);
        points[8 * 3..8 * 3 + 2].copy_from_slice(&[68.0, 117.0]);
        assert!(measure(crop, &points, 320, 180).is_none());
    }
}

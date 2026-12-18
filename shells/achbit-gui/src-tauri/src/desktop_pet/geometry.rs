// The sprite scales. Keep a fixed row above it for a legible count, heart
// and sleep marks, even on the smallest pet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    pub width: f64,
    pub height: f64,
}

impl Frame {
    pub fn new(percent: u16) -> Result<Self, String> {
        if !(75..=200).contains(&percent) || percent % 5 != 0 {
            return Err("pet_size_out_of_bounds".into());
        }
        let scale = f64::from(percent) / 100.;
        Ok(Self {
            width: (68. * scale).ceil().max(64.),
            height: (50. * scale).ceil() + 22.,
        })
    }

    pub fn contains(self, [x, y]: [f64; 2]) -> bool {
        (0. ..=self.width).contains(&x) && (0. ..=self.height).contains(&y)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Bounds {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Bounds {
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self {
            left: x,
            top: y,
            right: x + width,
            bottom: y + height,
        }
    }

    // Only the part of a shared edge covered by both work areas is traversable.
    pub fn fits_across(self, a: Self, b: Self) -> bool {
        let horizontal = (a.right == b.left || b.right == a.left)
            && self.top >= a.top.max(b.top)
            && self.bottom <= a.bottom.min(b.bottom)
            && self.left >= a.left.min(b.left)
            && self.right <= a.right.max(b.right);
        let vertical = (a.bottom == b.top || b.bottom == a.top)
            && self.left >= a.left.max(b.left)
            && self.right <= a.right.min(b.right)
            && self.top >= a.top.min(b.top)
            && self.bottom <= a.bottom.max(b.bottom);
        horizontal || vertical
    }
}

// Remember no dimensions. A name can survive a resolution or layout change,
// but identical models can share one name and are distinguished by origin.
#[derive(Clone, PartialEq)]
pub(super) struct ScreenAnchor {
    pub name: Option<String>,
    pub origin: [i32; 2],
}

impl ScreenAnchor {
    pub fn index_in(&self, screens: &[Self]) -> Option<usize> {
        if let Some(index) = screens.iter().position(|screen| screen == self) {
            return Some(index);
        }
        let name = self.name.as_ref()?;
        let mut matches = screens
            .iter()
            .enumerate()
            .filter(|(_, screen)| screen.name.as_ref() == Some(name));
        let (index, _) = matches.next()?;
        matches.next().is_none().then_some(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_pet_can_straddle_only_a_continuous_work_area() {
        let main = Bounds::new(0., 0., 3840., 2088.);
        let right = Bounds::new(3840., 0., 3840., 2088.);
        for x in [3835., 3845.] {
            let pet = Bounds::new(x - 64., 1361., 128., 128.);
            assert!(pet.fits_across(main, right));
            assert!(pet.fits_across(right, main));
            assert!(!pet.fits_across(main, Bounds::new(3880., 0., 3840., 2088.)));
            assert!(!pet.fits_across(main, Bounds::new(3840., 1400., 3840., 2088.)));
        }
        let above = Bounds::new(-100., -1080., 1920., 1080.);
        assert!(Bounds::new(64., -40., 128., 128.).fits_across(main, above));
        assert!(!Bounds::new(-20., -40., 128., 128.).fits_across(main, above));
        assert!(!Bounds::new(-20., 300., 128., 128.).fits_across(main, right));
    }

    #[test]
    fn resize_finds_the_live_display_or_returns_to_the_workbench() {
        let screen = |name: Option<&str>, x| ScreenAnchor {
            name: name.map(str::to_owned),
            origin: [x, 0],
        };
        let external = screen(Some("external"), -1920);
        let main = screen(Some("built-in"), 0);
        let resized = screen(Some("external"), -1280);
        assert_eq!(external.index_in(&[main.clone(), resized.clone()]), Some(1));
        assert_eq!(external.index_in(&[main.clone()]), None);
        assert_eq!(external.index_in(&[]), None);

        let other = screen(Some("external"), 1600);
        assert_eq!(
            external.index_in(&[other.clone(), external.clone()]),
            Some(1)
        );
        assert_eq!(external.index_in(&[other, resized]), None);
        let unnamed = screen(None, -1000);
        assert_eq!(unnamed.index_in(&[main, unnamed.clone()]), Some(1));
        assert_eq!(unnamed.index_in(&[screen(None, 0)]), None);
    }

    #[test]
    fn sizes_keep_the_original_window_and_the_whole_grab_area() {
        assert_eq!(
            Frame::new(100).unwrap(),
            Frame {
                width: 68.,
                height: 72.
            }
        );
        for size in (75..=200).step_by(5) {
            let frame = Frame::new(size).unwrap();
            let scale = f64::from(size) / 100.;
            assert!(frame.height >= 50. * scale + 22.);
            assert!(frame.width >= 60. * scale + 6.);
            assert!(frame.contains([frame.width - 1., frame.height - 1.]));
            assert!(!frame.contains([frame.width + 1., 0.]));
            assert!(!frame.contains([0., frame.height + 1.]));
            assert!(!frame.contains([0., f64::NAN]));
        }
        for size in [0, 74, 79, 201, u16::MAX] {
            assert!(Frame::new(size).is_err());
        }
    }
}

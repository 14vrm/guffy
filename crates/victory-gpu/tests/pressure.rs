#[path = "../src/cardmem/pressure.rs"]
mod pressure;

use pressure::{Pressure, Sample};

const ROOM: Sample = Sample {
    refused: 0,
    pool_milli: 950,
    card_floor: Some(0),
};
const REFUSED: Sample = Sample { refused: 1, ..ROOM };

fn steps(p: &mut Pressure, sample: Sample, frames: usize) -> Vec<u32> {
    (0..frames).filter_map(|_| p.step(sample)).collect()
}

#[test]
fn recovery_accelerates_after_repeated_reversals() {
    let mut p = Pressure::default();
    assert_eq!(steps(&mut p, REFUSED, 32), [1, 2, 3, 4]);
    for wait in [150, 300, 600] {
        assert_eq!(steps(&mut p, ROOM, wait), [3]);
        assert_eq!(steps(&mut p, REFUSED, 8), [4]);
    }
    for (level, wait) in [(3, 1200), (2, 600), (1, 300), (0, 150)] {
        assert!(steps(&mut p, ROOM, wait - 1).is_empty());
        assert_eq!(p.step(ROOM), Some(level));
    }
    assert_eq!(p.bounces, 0);
}

#[test]
fn full_pool_requires_observed_room_and_no_new_failures() {
    let mut p = Pressure::default();
    steps(&mut p, REFUSED, 32);
    for floor in [None, Some(2)] {
        assert!(
            steps(
                &mut p,
                Sample {
                    card_floor: floor,
                    pool_milli: 900,
                    ..ROOM
                },
                5000
            )
            .is_empty()
        );
    }
    assert!(steps(&mut p, ROOM, 149).is_empty());
    assert_eq!(p.step(REFUSED), None);
    assert!(steps(&mut p, ROOM, 149).is_empty());
    assert_eq!(p.step(ROOM), Some(3));
    assert_eq!(
        steps(
            &mut p,
            Sample {
                card_floor: Some(2),
                pool_milli: 899,
                ..ROOM
            },
            1000
        ),
        [2]
    );
}

#[test]
fn a_reversal_counts_only_once_even_if_pressure_keeps_rising() {
    let mut p = Pressure::default();
    steps(&mut p, REFUSED, 16);
    assert_eq!(steps(&mut p, ROOM, 150), [1]);
    assert_eq!(steps(&mut p, REFUSED, 24), [2, 3, 4]);
    assert_eq!(p.bounces, 1);
    assert!(steps(&mut p, ROOM, 299).is_empty());
    assert_eq!(p.step(ROOM), Some(3));
}

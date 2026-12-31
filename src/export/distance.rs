//! `distance_traveled` on physics time.
//!
//! The graphics sidecar stores no timestamps and no physics index, so its
//! samples have to be placed on the physics clock some other way:
//!
//! - *Index / 60 Hz* is wrong. The recorder doesn't sample at 60 Hz: in the
//!   same loop turn that stored a physics sample, it stores a graphics sample
//!   if at least 16 ms passed since the previous one (`src/main.rs`). With
//!   physics steps of about 3 ms that is every sixth sample, about 55 Hz, and
//!   the error grows to many seconds over a stage.
//! - `acr_compare_gfx_physics` spreads the graphics samples evenly over the
//!   physics samples. That fixes both ends but not hitches in between.
//! - `game_clock_sync` concerns a different file, written by an external mod.
//!
//! This module instead repeats the recorder's 16 ms rule on the recorded
//! physics capture times, which yields the physics sample each graphics sample
//! was taken with. The rule predicts how many graphics samples there must be;
//! if the real number doesn't agree, the streams can't be matched and there is
//! no distance channel. A remaining difference of up to 1 % (samples right at
//! the 16 ms limit) is spread evenly. Where both streams carry positions, they
//! are compared as an independent check of the result.

use crate::record::{GraphicsRecord, PhysicsRecord};

/// The recorder's minimum time between graphics samples (`src/main.rs`).
const GRAPHICS_INTERVAL_SEC: f64 = 0.016;
/// Accepted difference between predicted and actual graphics sample count.
const MAX_COUNT_MISMATCH: f64 = 0.01;
const MIN_COUNT_TOLERANCE: usize = 3;
/// Between two graphics samples, a drop or jump beyond this is a restart or a
/// teleport and not driving. 5 m in 16 ms would be over 1000 km/h.
const DISCONTINUITY_M: f64 = 5.0;
/// A channel that never moves this far carries no information.
const MIN_RANGE_M: f64 = 1.0;
/// Position check: only samples at this speed or more tell anything about time.
const CHECK_MIN_SPEED_MPS: f64 = 10.0;
/// Position check: largest accepted median time error in any tenth of the run.
const CHECK_MAX_LAG_SEC: f64 = 0.25;

/// Distance (m) for every record in `physics`, or the reason there is none.
/// `physics` must have capture times (`ensure_capture_times`).
pub fn distance_on_physics_time(
    physics: &[PhysicsRecord],
    graphics: &[GraphicsRecord],
) -> Result<Vec<f64>, String> {
    let values: Vec<f64> = graphics.iter().map(|g| f64::from(g.distance_traveled)).collect();
    if values.len() < 2 || physics.is_empty() {
        return Err("too few samples".into());
    }
    if values.iter().any(|v| !v.is_finite()) {
        return Err("the graphics stream contains invalid distances".into());
    }
    let (min, max) = values
        .iter()
        .fold((f64::MAX, f64::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    if max - min < MIN_RANGE_M {
        return Err("the game reported no distance".into());
    }

    let times: Vec<f64> = physics.iter().map(|r| r.capture_time_sec).collect();
    let at = graphics_sample_positions(&times, graphics.len())?;
    check_positions(physics, graphics, &at)?;

    let knots: Vec<(f64, f64)> = at.iter().zip(&values).map(|(&i, &v)| (times[i], v)).collect();
    Ok(interpolate(&times, &knots))
}

/// Time of every graphics sample in seconds after the first physics sample, on
/// the same scale as the exported physics times. If the streams can't be
/// matched, the samples are spread evenly over the recording, and the second
/// value says why. `physics` must have capture times (`ensure_capture_times`).
pub fn graphics_times(
    physics: &[PhysicsRecord],
    graphics: &[GraphicsRecord],
) -> (Vec<f64>, Option<String>) {
    let times: Vec<f64> = physics.iter().map(|r| r.capture_time_sec).collect();
    let (Some(first), Some(last)) = (times.first(), times.last()) else {
        return (vec![0.0; graphics.len()], Some("no physics samples".into()));
    };
    let matched = if graphics.len() < 2 {
        Err("too few samples".into())
    } else {
        graphics_sample_positions(&times, graphics.len())
            .and_then(|at| check_positions(physics, graphics, &at).map(|()| at))
    };
    match matched {
        Ok(at) => (at.iter().map(|&i| times[i] - first).collect(), None),
        Err(reason) => {
            let step = (last - first).max(0.0) / graphics.len().saturating_sub(1).max(1) as f64;
            ((0..graphics.len()).map(|i| i as f64 * step).collect(), Some(reason))
        }
    }
}

/// Index into `times` of the physics sample each of `count` graphics samples
/// was taken with.
fn graphics_sample_positions(times: &[f64], count: usize) -> Result<Vec<usize>, String> {
    if !times.is_sorted() {
        return Err("physics capture times are not increasing".into());
    }
    let mut predicted = Vec::with_capacity(count + 16);
    // The recorder's timers start together with the capture clock.
    let mut last = 0.0;
    for (i, &t) in times.iter().enumerate() {
        if t - last >= GRAPHICS_INTERVAL_SEC {
            predicted.push(i);
            last = t;
        }
    }
    let tolerance = ((count as f64 * MAX_COUNT_MISMATCH) as usize).max(MIN_COUNT_TOLERANCE);
    if predicted.len() < 2 || predicted.len().abs_diff(count) > tolerance {
        return Err(format!(
            "graphics and physics streams don't line up ({count} graphics samples, {} expected)",
            predicted.len()
        ));
    }
    let scale = (predicted.len() - 1) as f64 / (count - 1) as f64;
    Ok((0..count)
        .map(|i| predicted[((i as f64 * scale).round() as usize).min(predicted.len() - 1)])
        .collect())
}

/// Compare the car position in the graphics stream with the centre of the four
/// tyre contacts in the matched physics sample. The two differ by a constant;
/// what changes beyond that is timing error times speed. Skipped (accepted)
/// when either stream has no positions.
fn check_positions(
    physics: &[PhysicsRecord],
    graphics: &[GraphicsRecord],
    at: &[usize],
) -> Result<(), String> {
    let mut samples: Vec<(f64, f64, f64)> = Vec::new(); // dx, dz, speed
    for (g, &i) in graphics.iter().zip(at) {
        let p = &physics[i];
        let speed = f64::from(p.speed_kmh) / 3.6;
        let c = &p.tyre_contact_point;
        let wheels = [&c.front_left, &c.front_right, &c.rear_left, &c.rear_right];
        let has_physics = wheels.iter().all(|w| w.x != 0.0 || w.z != 0.0);
        let has_graphics = g.car_coordinates_x != 0.0 || g.car_coordinates_z != 0.0;
        if speed < CHECK_MIN_SPEED_MPS || !has_physics || !has_graphics {
            continue;
        }
        let cx = wheels.iter().map(|w| f64::from(w.x)).sum::<f64>() / 4.0;
        let cz = wheels.iter().map(|w| f64::from(w.z)).sum::<f64>() / 4.0;
        let (dx, dz) = (f64::from(g.car_coordinates_x) - cx, f64::from(g.car_coordinates_z) - cz);
        if dx.is_finite() && dz.is_finite() {
            samples.push((dx, dz, speed));
        }
    }
    if samples.len() < 100 {
        return Ok(());
    }
    let offset_x = median(samples.iter().map(|s| s.0).collect());
    let offset_z = median(samples.iter().map(|s| s.1).collect());
    let worst = samples
        .chunks(samples.len().div_ceil(10))
        .map(|part| {
            median(
                part.iter()
                    .map(|(dx, dz, v)| (dx - offset_x).hypot(dz - offset_z) / v)
                    .collect(),
            )
        })
        .fold(0.0, f64::max);
    if worst > CHECK_MAX_LAG_SEC {
        return Err(format!(
            "graphics and physics positions disagree by about {worst:.1} s"
        ));
    }
    Ok(())
}

fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mid = values.len() / 2;
    *values.select_nth_unstable_by(mid, f64::total_cmp).1
}

/// Linear between `knots`, held before the first and after the last one, and
/// held (not ramped) across a discontinuity. Both inputs increase in time.
fn interpolate(times: &[f64], knots: &[(f64, f64)]) -> Vec<f64> {
    let mut k = 0;
    times
        .iter()
        .map(|&t| {
            while k + 1 < knots.len() && knots[k + 1].0 <= t {
                k += 1;
            }
            let (t0, v0) = knots[k];
            match knots.get(k + 1) {
                Some(&(t1, v1)) if t > t0 && t1 > t0 && (v1 - v0).abs() <= DISCONTINUITY_M => {
                    v0 + (v1 - v0) * (t - t0) / (t1 - t0)
                }
                _ => v0,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::test_support::{minimal_graphics_record, minimal_physics_record};

    /// What the recorder writes for a car at `position(t)` metres, with a
    /// physics sample at each of `times`.
    fn record(times: &[f64], position: impl Fn(f64) -> f64) -> (Vec<PhysicsRecord>, Vec<GraphicsRecord>) {
        let mut physics = Vec::new();
        let mut graphics = Vec::new();
        let mut last = 0.0;
        for &t in times {
            let x = position(t);
            let mut p = minimal_physics_record();
            p.capture_time_sec = t;
            p.speed_kmh = ((position(t + 1e-3) - x) * 1e3 * 3.6) as f32;
            let c = &mut p.tyre_contact_point;
            for w in [&mut c.front_left, &mut c.front_right, &mut c.rear_left, &mut c.rear_right] {
                w.x = (1000.0 + x) as f32;
                w.z = 50.0;
            }
            physics.push(p);
            if t - last >= 0.016 {
                last = t;
                let mut g = minimal_graphics_record();
                g.distance_traveled = x as f32;
                g.car_coordinates_x = (1000.3 + x) as f32;
                g.car_coordinates_z = 50.2;
                graphics.push(g);
            }
        }
        (physics, graphics)
    }

    /// ~318 Hz with jitter, and a 1.5 s hitch after 20 s.
    fn uneven_times(n: usize) -> Vec<f64> {
        let mut t = 0.0;
        (0..n)
            .map(|i| {
                t += 0.00314 + 0.0006 * ((i * 7919 % 13) as f64 / 13.0 - 0.5);
                if i == 6400 {
                    t += 1.5;
                }
                t
            })
            .collect()
    }

    #[test]
    fn follows_the_car_over_a_long_uneven_recording() {
        let times = uneven_times(60_000);
        let position = |t: f64| 25.0 * t + 40.0 * (t / 5.0).sin();
        let (physics, graphics) = record(&times, position);
        // Not the nominal 60 Hz the sidecar header claims.
        assert!((graphics.len() as f64 / times.last().unwrap()) < 58.0);
        let d = distance_on_physics_time(&physics, &graphics).unwrap();
        assert_eq!(d.len(), physics.len());
        for (i, (&t, &got)) in times.iter().zip(&d).enumerate().skip(20) {
            assert!((got - position(t)).abs() < 0.6, "sample {i}: {got} vs {}", position(t));
        }
    }

    #[test]
    fn a_few_missing_samples_are_spread_out() {
        let times = uneven_times(60_000);
        let (physics, mut graphics) = record(&times, |t| 25.0 * t);
        let mut n = 0;
        graphics.retain(|_| {
            n += 1;
            n % 200 != 0
        });
        let d = distance_on_physics_time(&physics, &graphics).unwrap();
        for (&t, &got) in times.iter().zip(&d).skip(20) {
            assert!((got - 25.0 * t).abs() < 1.5, "{got} vs {}", 25.0 * t);
        }
    }

    #[test]
    fn streams_that_do_not_match_give_no_channel() {
        let times = uneven_times(20_000);
        let (physics, mut graphics) = record(&times, |t| 25.0 * t);
        graphics.truncate(graphics.len() * 9 / 10);
        let err = distance_on_physics_time(&physics, &graphics).unwrap_err();
        assert!(err.contains("line up"), "{err}");
    }

    #[test]
    fn a_missing_tail_within_the_count_tolerance_is_caught_by_position() {
        // 0.9 % of the samples missing at the end only: the count passes, but
        // stretching what is left puts the end of the run about 1.7 s off.
        let times = uneven_times(60_000);
        let (physics, mut graphics) = record(&times, |t| 25.0 * t);
        graphics.truncate(graphics.len() - graphics.len() * 9 / 1000);
        let err = distance_on_physics_time(&physics, &graphics).unwrap_err();
        assert!(err.contains("positions disagree"), "{err}");
    }

    #[test]
    fn graphics_times_follow_the_capture_clock() {
        let times = uneven_times(60_000);
        let (mut physics, graphics) = record(&times, |t| 25.0 * t);
        let (at, problem) = graphics_times(&physics, &graphics);
        assert_eq!(problem, None);
        assert_eq!(at.len(), graphics.len());
        for (t, g) in at.iter().zip(&graphics) {
            let expected = f64::from(g.distance_traveled) / 25.0 - times[0];
            assert!((t - expected).abs() < 0.02, "{t} vs {expected}");
        }

        // A sidecar that lost its second half can't be matched.
        let (at, problem) = graphics_times(&physics, &graphics[..graphics.len() / 2]);
        assert!(problem.unwrap().contains("line up"));
        assert!((at.last().unwrap() - (times.last().unwrap() - times[0])).abs() < 1e-6);

        assert_eq!(graphics_times(&physics, &graphics[..1]).0, vec![0.0]);
        assert!(graphics_times(&physics, &[]).0.is_empty());
        physics.clear();
        assert_eq!(graphics_times(&physics, &graphics[..2]).0, vec![0.0, 0.0]);
    }

    #[test]
    fn works_without_positions() {
        let times = uneven_times(20_000);
        let (physics, mut graphics) = record(&times, |t| 25.0 * t);
        for g in &mut graphics {
            g.car_coordinates_x = 0.0;
            g.car_coordinates_z = 0.0;
        }
        assert!(distance_on_physics_time(&physics, &graphics).is_ok());
    }

    #[test]
    fn unusable_distances_give_no_channel() {
        let times = uneven_times(2_000);
        let (physics, graphics) = record(&times, |_| 0.0);
        assert!(distance_on_physics_time(&physics, &graphics).unwrap_err().contains("no distance"));
        let (physics, mut graphics) = record(&times, |t| 25.0 * t);
        graphics[5].distance_traveled = f32::NAN;
        assert!(distance_on_physics_time(&physics, &graphics).is_err());
        assert!(distance_on_physics_time(&physics, &[]).is_err());
        assert!(distance_on_physics_time(&[], &graphics).is_err());
    }

    #[test]
    fn a_restart_is_a_step_and_not_a_ramp() {
        let times: Vec<f64> = (0..=10).map(f64::from).collect();
        let d = interpolate(&times, &[(2.0, 100.0), (4.0, 102.0), (8.0, 0.0)]);
        assert_eq!(d, vec![100.0, 100.0, 100.0, 101.0, 102.0, 102.0, 102.0, 102.0, 0.0, 0.0, 0.0]);
    }
}

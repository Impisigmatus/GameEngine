use crate::network::protocol::WorldClock;

pub(crate) const DEFAULT_RATE: u32 = 60;
pub(crate) const MAX_RATE: u32 = SECONDS_PER_DAY;
pub(crate) const MAX_SIM_RATE: u32 = 4;
const TICKS_PER_SECOND: u64 = 20;
const HOUR: u32 = 3600;
const SECONDS_PER_DAY: u32 = 24 * HOUR;

#[derive(Default)]
pub(crate) struct Clock {
    units: u64,
}

impl Clock {
    pub(crate) fn advance(&mut self, rate: u32) {
        self.units += u64::from(rate);
    }

    pub(crate) fn reading(&self) -> WorldClock {
        let seconds = self.units / TICKS_PER_SECOND + u64::from(8 * HOUR);
        WorldClock {
            day: seconds / u64::from(SECONDS_PER_DAY) + 1,
            second_of_day: (seconds % u64::from(SECONDS_PER_DAY)) as u32,
        }
    }
}

pub(crate) fn valid(reading: &WorldClock) -> bool {
    reading.day > 0 && reading.second_of_day < SECONDS_PER_DAY
}

pub(crate) fn night(reading: &WorldClock) -> bool {
    !(6 * HOUR..18 * HOUR).contains(&reading.second_of_day)
}

pub(crate) fn ambient(reading: &WorldClock) -> [f32; 3] {
    let second = reading.second_of_day;
    let daylight = match second {
        18_000..21_600 => (second - 5 * HOUR) as f32 / HOUR as f32,
        21_600..64_800 => 1.0,
        64_800..68_400 => (19 * HOUR - second) as f32 / HOUR as f32,
        _ => 0.0,
    };
    [0.35, 0.46, 0.68].map(|dark| dark + (1.0 - dark) * daylight)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize, Debug)]
    struct Case {
        rate: u32,
        ticks: u32,
        day: u64,
        second_of_day: u32,
        night: bool,
    }

    #[test]
    fn clock_matches_server_fixtures() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../examples/server/cmd/topdown/clock-cases.json"
        ))
        .unwrap();
        for case in cases {
            let mut clock = Clock::default();
            for _ in 0..case.ticks {
                clock.advance(case.rate);
            }
            let reading = clock.reading();
            assert!(valid(&reading));
            assert_eq!(reading.day, case.day, "{case:?}");
            assert_eq!(reading.second_of_day, case.second_of_day, "{case:?}");
            assert_eq!(night(&reading), case.night, "{case:?}");
        }
    }
}

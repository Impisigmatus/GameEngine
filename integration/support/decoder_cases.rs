//! Bounded synthetic inputs for decoder tests. Ordinary tests do a short pass.

use std::{
    env,
    time::{Duration, Instant},
};

pub fn exercise(seeds: &[&[u8]], max_size: usize, mut check: impl FnMut(usize, &[u8])) {
    let duration = env::var("GAMEENGINE_DECODER_SECONDS").ok().map(|value| {
        let seconds = value
            .parse::<u64>()
            .expect("decoder duration must be in seconds");
        assert!((1..=600).contains(&seconds));
        Duration::from_secs(seconds)
    });
    let replay = env::var("GAMEENGINE_DECODER_CASE")
        .ok()
        .map(|case| case.parse::<u64>().expect("invalid decoder mutation index"));
    let started = Instant::now();
    for (index, seed) in seeds.iter().enumerate() {
        assert!(seed.len() <= max_size);
        check(index, seed);
    }
    let mut random = 0x6149_e8d3_u32;
    let mut next = || {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        random as usize
    };
    let mut input = Vec::new();
    let mut cases = 0_u64;
    while replay.map_or_else(
        || duration.map_or(cases < 128, |duration| started.elapsed() < duration),
        |case| cases <= case,
    ) {
        let seed = next() % seeds.len();
        let source = seeds[seed];
        input.clear();
        input.extend_from_slice(source);
        let edits = 1 + next() % 8;
        for _ in 0..edits {
            match next() % 5 {
                0 => input.truncate(next() % (input.len() + 1)),
                1 if !input.is_empty() => {
                    let index = next() % input.len();
                    input[index] ^= 1 << (next() % 8);
                }
                2 if !input.is_empty() => {
                    let index = next() % input.len();
                    input[index] = next() as u8;
                }
                3 if input.len() < max_size => {
                    let index = next() % (input.len() + 1);
                    input.insert(index, next() as u8);
                }
                _ if !input.is_empty() => {
                    let index = next() % input.len();
                    input.remove(index);
                }
                _ => {}
            }
        }
        if replay.is_none_or(|case| case == cases) {
            let case = CaseNumber {
                number: cases,
                seed,
            };
            check(seed, &input);
            drop(case);
        }
        cases += 1;
    }
    println!("DECODER_CASES {cases}");
}

struct CaseNumber {
    number: u64,
    seed: usize,
}

impl Drop for CaseNumber {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("Decoder mutation {}, seed {}", self.number, self.seed);
        }
    }
}

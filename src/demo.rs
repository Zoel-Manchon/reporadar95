//! Datos inventados para el modo demo (sin token). Deterministas para un mismo día.

use crate::github::{Day, Repo, Report, User};
use std::time::{SystemTime, UNIX_EPOCH};

const REPOS: &[(&str, bool, bool)] = &[
    // (nombre, privado, parece bot)
    ("pixel-forge", false, true),
    ("rusty-router", false, true),
    ("lofi-synth", false, false),
    ("terminal-garden", false, true),
    ("api-gateway", true, false),
    ("dotfiles", false, false),
    ("neon-tetris", false, true),
    ("home-lab", true, false),
    ("weather-mesh", false, true),
    ("tiny-kv", false, true),
    ("blog", false, false),
    ("ml-notebooks", true, false),
    ("cli-pomodoro", false, true),
    ("old-website", false, false),
    ("secret-sauce", true, false),
    ("vim-config", false, false),
];

struct Lcg(u64);
impl Lcg {
    fn next(&mut self, max: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % max.max(1)
    }
}

/// Días desde 1970-01-01 → (año, mes, día). Algoritmo de Howard Hinnant.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

pub fn report() -> Report {
    let today = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        / 86_400) as i64;
    let mut rng = Lcg(today as u64);
    let mut repos = REPOS
        .iter()
        .enumerate()
        .map(|(i, &(name, private, botty))| {
            let weight = 16 - i as u64;
            let mut clone_days = Vec::new();
            let (mut clones, mut uniq_sum) = (0, 0);
            for back in (0..14).rev() {
                let count = rng.next(weight / 2 + 2) + u64::from(rng.next(9) == 0) * weight;
                if count == 0 {
                    continue;
                }
                let uniques = if private { 1 } else { (count * 3 / 4).max(1) };
                let (y, m, d) = civil(today - back);
                clone_days.push(Day {
                    timestamp: format!("{y}-{m:02}-{d:02}T00:00:00Z"),
                    count,
                    uniques,
                });
                clones += count;
                uniq_sum += uniques;
            }
            let clone_uniques = if private {
                1 + rng.next(2)
            } else {
                (uniq_sum * 2 / 3).max(u64::from(clones > 0))
            };
            let view_uniques = if botty {
                rng.next(2)
            } else {
                2 + rng.next(weight)
            };
            Repo {
                name: format!("retro-dev/{name}"),
                private,
                fork: false,
                owned: true,
                clones: Some(clones),
                clone_uniques: Some(clone_uniques),
                views: Some(view_uniques * (1 + rng.next(3))),
                view_uniques: Some(view_uniques),
                clone_days,
                ..Default::default()
            }
        })
        .collect::<Vec<_>>();
    repos.sort_by_key(|r| std::cmp::Reverse(r.clones));
    Report {
        user: User {
            login: "retro-dev".into(),
            name: Some("Usuario de demostración".into()),
            avatar_url: String::new(),
        },
        repos,
        truncated: false,
        rate_remaining: None,
        demo: true,
    }
}

//! Datos inventados para el modo demo (sin token). Cada repo tiene cada día siempre los mismos números,
//! así que el informe de 14 días y el historial largo coinciden.

use crate::{
    github::{Day, Repo, Report, User},
    history::HistoryDay,
};
use std::{
    ops::RangeInclusive,
    time::{SystemTime, UNIX_EPOCH},
};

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

/// Días que "lleva guardando" el historial de la demo.
const SAVED: i64 = 900;
/// Hueco del historial, como si el servidor hubiera estado apagado más de 14 días.
const OFF: RangeInclusive<i64> = 180..=205;

/// SplitMix64: da números bien repartidos aunque las semillas sean consecutivas.
struct Rng(u64);
impl Rng {
    fn next(&mut self, max: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % max.max(1)
    }
}

fn today() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    (secs / 86_400) as i64
}

/// Días desde 1970-01-01 → `AAAA-MM-DD`. Algoritmo de Howard Hinnant.
fn date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y}-{m:02}-{d:02}")
}

/// Números de un repo en un día: clones, clonadores únicos, visitas y visitantes únicos.
fn numbers(i: usize, day: i64) -> [u64; 4] {
    let (_, private, botty) = REPOS[i];
    let mut rng = Rng(day as u64 * 64 + i as u64);
    let weight = 16 - i as u64;
    // El interés sube y baja despacio, entre el 40 % y el 100 %, y cada repo a su ritmo.
    let week = (day as u64 / 7 + i as u64 * 11) % 40;
    let level = 40 + 3 * week.min(40 - week);
    let clones = rng.next((weight / 2 + 2) * level / 100 + 1)
        + u64::from(rng.next(9) == 0) * weight
        + u64::from(rng.next(90) == 0) * weight * 3;
    let clone_uniques = match clones {
        0 => 0,
        _ if private => 1,
        n => (n * 3 / 4).max(1),
    };
    let view_uniques = if botty {
        u64::from(rng.next(9) == 0)
    } else {
        rng.next(weight / 4 + 2)
    };
    let views = view_uniques * (1 + rng.next(3));
    [clones, clone_uniques, views, view_uniques]
}

pub fn report() -> Report {
    let today = today();
    let mut repos = REPOS
        .iter()
        .enumerate()
        .map(|(i, &(name, private, botty))| {
            // Como GitHub: 14 días completos, con sus ceros y sin el de hoy.
            let days: Vec<_> = (1..=14)
                .rev()
                .map(|back| (date(today - back), numbers(i, today - back)))
                .collect();
            let list = |k: usize| {
                days.iter()
                    .map(|(day, n)| Day {
                        timestamp: format!("{day}T00:00:00Z"),
                        count: n[k],
                        uniques: n[k + 1],
                    })
                    .collect::<Vec<_>>()
            };
            let total = |k: usize| days.iter().map(|(_, n)| n[k]).sum::<u64>();
            // Quien repite otro día no cuenta dos veces: el total está entre el mejor día y la suma.
            let uniques = |k: usize, same_person: bool| {
                let best = days.iter().map(|(_, n)| n[k]).max().unwrap_or(0);
                if same_person {
                    best
                } else {
                    best.max(total(k) * 2 / 3)
                }
            };
            Repo {
                id: i as u64,
                name: format!("retro-dev/{name}"),
                private,
                fork: false,
                owned: true,
                clones: Some(total(0)),
                clone_uniques: Some(uniques(1, private)),
                views: Some(total(2)),
                view_uniques: Some(uniques(3, botty)),
                clone_days: list(0),
                view_days: list(2),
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

/// Historial largo de esos repos. No todos empiezan a la vez: los menos populares son más nuevos.
pub fn history(ids: &[u64]) -> Vec<HistoryDay> {
    let today = today();
    (1..=SAVED)
        .rev()
        .filter(|back| !OFF.contains(back))
        .filter_map(|back| {
            let found: Vec<_> = ids
                .iter()
                .filter(|&&id| back <= SAVED - 40 * id as i64)
                .map(|&id| numbers(id as usize, today - back))
                .collect();
            let sum = |k: usize| Some(found.iter().map(|n| n[k]).sum());
            (!found.is_empty()).then(|| HistoryDay {
                day: date(today - back),
                clones: sum(0),
                clone_uniques: sum(1),
                views: sum(2),
                view_uniques: sum(3),
                clone_repos: found.len() as u64,
                view_repos: found.len() as u64,
            })
        })
        .collect()
}

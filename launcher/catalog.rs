// Generate the C++ selector data from the same registry as the F10 menu.
#[allow(dead_code)]
#[path = "../crates/victory-game/src/settings.rs"]
mod settings;
use std::collections::BTreeMap;

fn main() {
    let mut profiles = BTreeMap::new();
    // Quality columns in order: Series S, Series X, PS5, PS5 Pro, Low-end, Max quality.
    for line in include_str!("presets.txt").lines() {
        let mut row = line.split_whitespace();
        let key = row.next().unwrap();
        let values: [&str; 6] = row.collect::<Vec<_>>().try_into().unwrap();
        assert!(profiles.insert(key, values).is_none());
    }
    println!("static const std::vector<Option> catalog = {{");
    for s in settings::SETTINGS.iter().filter(|s| s.launcher_advanced()) {
        let preset = profiles.remove(s.key).unwrap_or([""; 6]);
        let choices: Vec<_> = s.choices.iter().map(|c| c.text).collect();
        for v in preset {
            assert!(v.is_empty() || choices.contains(&v), "{}: {v}", s.key);
        }
        print!(
            "{{{:?},{:?},{:?},{},{{",
            s.key,
            s.label,
            s.about,
            matches!(s.page, settings::Page::Untested)
        );
        for v in choices {
            print!("{v:?},");
        }
        print!("}},{{");
        for v in preset {
            print!("{v:?},");
        }
        println!("}}}},");
    }
    assert!(profiles.is_empty(), "Unknown presets: {profiles:?}");
    println!("}};");
}

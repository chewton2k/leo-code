use super::animals::ANIMALS;
use super::*;

pub(super) const PICKS: [&str; 10] = ["leo", "pinch", "iris", "quill", "mochi", "ribbit", "bolt", "inky", "pip", "boo"];
pub(super) const HANDS: [&str; 3] = ["hand1", "hand2", "hand3"];

pub(super) struct Sprite {
    pub(super) name: &'static str,
    pub(super) eye_socket: char,
    pub(super) colors: &'static [(char, u32)],
    pub(super) rows: &'static [&'static str],
}

const SPRITES: [Sprite; 14] = [
    Sprite {
        name: "leo",
        eye_socket: 'Y',
        colors: &[('M', 0xb5652d), ('Y', 0xf0b54e), ('E', 0x1c1712), ('W', 0xf6f2e9), ('N', 0x6d3a22)],
        rows: &["................", "...MM......MM...", "..MYYMMMMMMYYM..", "..MMMMMMMMMMMM..", ".MMMMYYYYYYMMMM.", ".MMYYYYYYYYYYMM.", "MMYYEEYYYYEEYYMM", "MMYYEEYYYYEEYYMM", "MMYYYYYYYYYYYYMM", "MMYYWWWNNWWWYYMM", ".MMYWWWNNWWWYMM.", ".MMYWWNWWNWWYMM.", "..MMMWWWWWWMMM..", "...MMMMMMMMMM...", ".....MMMMMM.....", "................"],
    },
    Sprite {
        name: "pinch",
        eye_socket: 'W',
        colors: &[('C', 0xd9634c), ('D', 0x8e3526), ('E', 0x1c1712), ('W', 0xf6f2e9), ('L', 0xb34c38)],
        rows: &["................", ".CC..........CC.", "C..C........C..C", "CC.C........C.CC", ".CCC.WW..WW.CCC.", "..CC.WE..EW.CC..", "...CC.C..C.CC...", "....CCCCCCCC....", "..CCCCCCCCCCCC..", ".CCCCCCCCCCCCCC.", ".CCCCDCCCCDCCCC.", ".CCCCCDDDDCCCCC.", "..CCCCCCCCCCCC..", ".L.L.L....L.L.L.", "L..L..L..L..L..L", "................"],
    },
    Sprite {
        name: "iris",
        eye_socket: 'W',
        colors: &[('O', 0x8a74c4), ('B', 0x66528f), ('T', 0xc9bbe8), ('E', 0x1c1712), ('W', 0xf6f2e9), ('Y', 0xe8b04a)],
        rows: &["................", "..O..........O..", "..OO........OO..", "..OOOOOOOOOOOO..", ".OOWWWOOOOWWWOO.", ".OWWWWWOOWWWWWO.", ".OWWEEWOOWEEWWO.", ".OWWEEWOOWEEWWO.", ".OOWWWOYYOWWWOO.", ".OOOOOOYYOOOOOO.", ".OBOOTTTTTTOOBO.", ".OBBOTOTTOTOBBO.", ".OBBOTTTTTTOBBO.", "..OBOOTTTTOOBO..", "...OOOOOOOOOO...", ".....YY..YY....."],
    },
    Sprite {
        name: "quill",
        eye_socket: 'T',
        colors: &[('S', 0x8a6a4f), ('T', 0xecd2ac), ('E', 0x1c1712), ('N', 0x3a2a20), ('P', 0xd98f7e), ('M', 0x8c4a2e), ('F', 0xb98b66)],
        rows: &["................", ".....S..S..S....", "..S..SSSSSSS.S..", "...SSSSSSSSSSS..", ".SSSSSSSSSSSSSS.", "..SSSSSTTTTTSSS.", "SSSSSSTTTTTTTSS.", ".SSSSTTETTTETTT.", "SSSSSTTETTTETTT.", ".SSSSTTTTTTTTTTN", "SSSSSTPTTTTTPTNN", ".SSSSTTTTMMTTTT.", "..SSSSTTTTTTTT..", "...SSSSSSSSS....", "....FF....FF....", "................"],
    },
    Sprite {
        name: "mochi",
        eye_socket: 'K',
        colors: &[('K', 0x8d9db0), ('E', 0x1c1712), ('M', 0x4a586b), ('P', 0xe39a9a)],
        rows: &["................", "..K..........K..", "..KK........KK..", "..KPK......KPK..", "..KKKKKKKKKKKK..", ".KKKKKKKKKKKKKK.", ".KKKKKKKKKKKKKK.", ".KKEEKKKKKKEEKK.", ".KKEEKKKKKKEEKK.", ".KKKKKKPPKKKKKK.", ".KKKKMMKKMMKKKK.", "..KKKKKKKKKKKK..", "...KKKKKKKKKK...", "....KK....KK....", "................", "................"],
    },
    Sprite {
        name: "ribbit",
        eye_socket: 'W',
        colors: &[('G', 0x6fae72), ('L', 0xcfe3a8), ('W', 0xf6f2e9), ('E', 0x1c1712), ('P', 0xe39a9a), ('M', 0x2f5c38)],
        rows: &["................", "...WWW....WWW...", "..WWWWW..WWWWW..", "..WWEWW..WWEWW..", "..GWWWGGGGWWWG..", ".GGGGGGGGGGGGGG.", "GGGGGGGGGGGGGGGG", "GGPGGGGGGGGGGPGG", "GGGMGGGGGGGGMGGG", "GGGGMMMMMMMMGGGG", ".GGGGGGGGGGGGGG.", "..GGGLLLLLLGGG..", ".GG.GLLLLLLG.GG.", ".GG..GGGGGG..GG.", "GGGG.GG..GG.GGGG", "................"],
    },
    Sprite {
        name: "bolt",
        eye_socket: 'D',
        colors: &[('R', 0xa9b4bd), ('D', 0x3a434c), ('A', 0x8fd0e8), ('E', 0x8fd0e8)],
        rows: &["................", ".......A........", ".......R........", "...RRRRRRRRRR...", "..RRRRRRRRRRRR..", "..RDDDDDDDDDDR..", ".RRDEEDDDDEEDRR.", ".RRDEEDDDDEEDRR.", "..RDDDDDDDDDDR..", "..RRRRRRRRRRRR..", "...RRDADADARR...", "...RRRRRRRRRR...", ".....RR..RR.....", "....RRR..RRR....", "................", "................"],
    },
    Sprite {
        name: "inky",
        eye_socket: 'W',
        colors: &[('O', 0xd77fa1), ('W', 0xf6f2e9), ('E', 0x1c1712), ('M', 0x7c3657)],
        rows: &["................", ".....OOOOOO.....", "...OOOOOOOOOO...", "..OOOOOOOOOOOO..", "..OOOOOOOOOOOO..", "..OWWOOOOOOWWO..", "..OWEOOOOOOEWO..", "..OOOOOOOOOOOO..", "..OOOOOMMOOOOO..", "...OOOOOOOOOO...", "..OOOOOOOOOOOO..", ".OO.OO.OO.OO.OO.", ".O..OO.OO.OO..O.", "OO.OO..OO..OO.OO", "................", "................"],
    },
    Sprite {
        name: "pip",
        eye_socket: 'W',
        colors: &[('K', 0x46566e), ('W', 0xf6f2e9), ('E', 0x1c1712), ('Y', 0xe8a84a)],
        rows: &["................", ".....KKKKKK.....", "....KKKKKKKK....", "...KKWWKKWWKK...", "...KWWEWWEWWK...", "...KWWWYYWWWK...", "..KKWWYYYYWWKK..", ".KKKWWWWWWWWKKK.", ".KKWWWWWWWWWWKK.", "KK.WWWWWWWWWW.KK", "...WWWWWWWWWW...", "...KWWWWWWWWK...", "....KKKKKKKK....", "....YYY..YYY....", "................", "................"],
    },
    Sprite {
        name: "boo",
        eye_socket: 'H',
        colors: &[('H', 0xdcd8e8), ('E', 0x1c1712), ('P', 0xe8a6b0), ('M', 0x6d5f80)],
        rows: &["................", ".....HHHHHH.....", "...HHHHHHHHHH...", "..HHHHHHHHHHHH..", "..HHEEHHHHEEHH..", "..HHEEHHHHEEHH..", "..HHHHHHHHHHHH..", "..HPHHHMMHHHPH..", "..HHHHHHHHHHHH..", "..HHHHHHHHHHHH..", "..HHHHHHHHHHHH..", "..HHHHHHHHHHHH..", "..HH.HHH.HHH.H..", "..H...H...H.....", "................", "................"],
    },
    Sprite {
        name: "hand1",
        eye_socket: 'S',
        colors: &[('H', 0xdfcfba), ('S', 0xe9c49a), ('E', 0x1c1712), ('B', 0xc4803f), ('W', 0xf6f2e9)],
        rows: &["..HHHH..", ".HHHHHH.", "..SSSS..", ".SESSES.", "..SSSS..", ".BBBBBB.", ".BWBBWB.", "..B..B.."],
    },
    Sprite {
        name: "hand2",
        eye_socket: 'S',
        colors: &[('H', 0xb4cfe7), ('S', 0xe9c49a), ('E', 0x1c1712), ('B', 0x4e7aa3), ('W', 0xf6f2e9)],
        rows: &["..HHHH..", ".HHHHHH.", "..SSSS..", ".SESSES.", "..SSSS..", ".BBBBBB.", ".BWBBWB.", "..B..B.."],
    },
    Sprite {
        name: "hand3",
        eye_socket: 'S',
        colors: &[('H', 0x8db898), ('S', 0xe9c49a), ('E', 0x1c1712), ('B', 0x5a8566), ('W', 0xf6f2e9)],
        rows: &["..HHHH..", ".HHHHHH.", "..SSSS..", ".SESSES.", "..SSSS..", ".BBBBBB.", ".BWBBWB.", "..B..B.."],
    },
    Sprite {
        name: "chick",
        eye_socket: 'Y',
        colors: &[('Y', 0xf5d35e), ('O', 0xe8893a), ('P', 0xf2a6a0), ('E', 0x1c1712)],
        rows: &["............", ".....Y......", "....YYYY....", "...YYYYYY...", "..YYYYYYYY..", "..YEYYYYEY..", "..PYYOOYYP..", ".YYYYYYYYYY.", "..YYYYYYYY..", "...YYYYYY...", "....O..O....", "...OO..OO..."],
    },
];

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pose {
    Still,
    Working,
    Asleep,
}

/// A captain's character or a thread's animal; "bee 2" shares the bee.
fn lookup(name: &str) -> Option<&'static Sprite> {
    let name = name.split(' ').next()?;
    SPRITES.iter().chain(&ANIMALS).find(|s| s.name == name)
}

fn find(name: &str) -> &'static Sprite {
    lookup(name).unwrap_or(&SPRITES[4])
}

pub(crate) fn web_art() -> serde_json::Value {
    let art = SPRITES.iter().chain(&ANIMALS).map(|s| {
        let colors: serde_json::Map<_, _> = s.colors.iter().map(|(c, rgb)| (c.to_string(), format!("#{rgb:06x}").into())).collect();
        (s.name.to_string(), serde_json::json!({ "colors": colors, "rows": s.rows }))
    });
    serde_json::Value::Object(art.collect())
}

pub(super) fn has(name: &str) -> bool {
    lookup(name).is_some()
}

fn cell(sprite: &Sprite, ch: char, pose: Pose) -> Option<Color32> {
    let ch = if ch == 'E' && pose == Pose::Asleep { sprite.eye_socket } else { ch };
    let rgb = sprite.colors.iter().find(|(c, _)| *c == ch)?.1;
    let color = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
    Some(if pose == Pose::Asleep { color.gamma_multiply(0.6) } else { color })
}

pub(super) fn sprite(ui: &mut Ui, name: &str, size: f32, pose: Pose) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint(ui, rect, name, pose);
    }
    response
}

pub(super) fn paint(ui: &Ui, rect: egui::Rect, name: &str, pose: Pose) {
    let art = find(name);
    let dot = rect.width() / art.rows.len() as f32;
    let mut lift = 0.0;
    if pose == Pose::Working && ui.style().animation_time > 0.0 {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(400));
        if ui.input(|i| (i.time * 2.5) as u64) % 2 == 1 {
            lift = dot.max(1.0);
        }
    }
    let mut mesh = egui::Mesh::default();
    for (y, row) in art.rows.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            if let Some(color) = cell(art, ch, pose) {
                let min = rect.min + egui::vec2(x as f32 * dot, y as f32 * dot - lift);
                mesh.add_colored_rect(egui::Rect::from_min_size(min, egui::Vec2::splat(dot)), color);
            }
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_character_is_a_square_grid_with_a_colour_for_each_mark() {
        for art in SPRITES.iter().chain(&ANIMALS) {
            let width = art.rows.len();
            for row in art.rows {
                assert_eq!(row.chars().count(), width, "{}: {row}", art.name);
                assert!(row.chars().all(|c| c == '.' || cell(art, c, Pose::Still).is_some()), "{}: {row}", art.name);
            }
            assert!(cell(art, 'E', Pose::Asleep).is_some(), "{}: eye_socket {}", art.name, art.eye_socket);
        }
        assert_eq!(ANIMALS.iter().map(|s| s.name).collect::<Vec<_>>(), NAMES);
        assert!(PICKS.iter().chain(&HANDS).chain(NAMES).all(|name| find(name).name == *name));
        assert!(has("bee 2") && !has(""));
    }
}

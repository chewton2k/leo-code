use super::animals::ANIMALS;
use super::*;

pub(super) const PICKS: [&str; 21] = [
    "skipper", "flint", "astrid", "basil", "sloane", "ace",
    "reine", "kenji", "coral", "dusty", "nile",
    "leo", "pinch", "iris", "quill", "mochi", "ribbit", "bolt", "inky", "pip", "boo",
];
pub(super) const HANDS: [&str; 3] = ["hand1", "hand2", "hand3"];

pub(super) struct Sprite {
    pub(super) name: &'static str,
    pub(super) eye_socket: char,
    pub(super) colors: &'static [(char, u32)],
    pub(super) rows: &'static [&'static str],
}

const SPRITES: [Sprite; 25] = [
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
    Sprite {
        name: "skipper",
        eye_socket: 'S',
        colors: &[('W', 0xf1efe8), ('N', 0x2b3a5c), ('G', 0xe8b04a), ('K', 0x15161a), ('S', 0xe2b08a), ('M', 0x9a5a48), ('E', 0x1c1712)],
        rows: &["................", "....WWWWWWWW....", "..WWWWWWWWWWWW..", "..WWWWWWWWWWWW..", "...NNNNGGNNNN...", "..KKKKKKKKKKKK..", "...SSSSSSSSSS...", "...SSEESSEESS...", "...SSEESSEESS...", "...WWSSSSSSWW...", "...WWWWMMWWWW...", "...WWWWWWWWWW...", "....WWWWWWWW....", "..NNNWWWWWWNNN..", ".NNNNNWWWWNNNNN.", ".NNGNNNNNNNNGNN."],
    },
    Sprite {
        name: "flint",
        eye_socket: 'S',
        colors: &[('R', 0xb63f3a), ('W', 0xefe9dc), ('K', 0x26242a), ('S', 0xc98f68), ('H', 0x4a3328), ('M', 0x7c3b30), ('N', 0x2f4a63), ('E', 0x1c1712)],
        rows: &["................", ".....RRRRRR.....", "...RRRRRRRRRR...", "..RRWRRRRRWRRR..", "..RRRRRWRRRRRRR.", "..RRRRRRRRRRRRRR", "...KKKKKKKSSS.RR", "...SKKKKSEESS.R.", "...SKKKKSEESS...", "...SSKKSSSSSS...", "...HHSSMMMSHH...", "....HHHHHHHH....", "......HHHH......", "...KKWWWWWWKK...", "..KKKNNNNNNKKK..", "..KKKWWWWWWKKK.."],
    },
    Sprite {
        name: "astrid",
        eye_socket: 'S',
        colors: &[('W', 0xefe6d0), ('G', 0x8f979e), ('A', 0x5f676e), ('Y', 0xe3b655), ('S', 0xf0c8a4), ('M', 0xb5655a), ('B', 0x4d6b58), ('R', 0xa8483c), ('E', 0x1c1712)],
        rows: &[".W............W.", ".WW..GGGGGG..WW.", ".WWGGGGGGGGGGWW.", "..WGGGGAAGGGGW..", "...GGGGAAGGGG...", "...AAAAAAAAAA...", "..YSSSSAASSSSY..", "..YSSEESSEESSY..", "..YSSEESSEESSY..", "..YSSSSSSSSSSY..", "..YYSSSMMSSSYY..", "..Y.SSSSSSSS.Y..", "..Y...SSSS...Y..", "..YBBBBBBBBBBY..", "..RBBBBBBBBBBR..", "..YBBBBBBBBBBY.."],
    },
    Sprite {
        name: "basil",
        eye_socket: 'S',
        colors: &[('W', 0xf4f2ec), ('L', 0xcfcbbf), ('S', 0xe6b58e), ('P', 0xd48a6e), ('H', 0x5a3a28), ('M', 0xa34e42), ('R', 0xc0453d), ('K', 0x3a3a40), ('E', 0x1c1712)],
        rows: &["....WWWWWWWW....", "..WWWWWWWWWWWW..", "..WWWWWWWWWWWW..", "...WWWWWWWWWW...", "...WLWWLWWLWW...", "...LLLLLLLLLL...", "...SSSSSSSSSS...", "...SSEESSEESS...", "...SSEESSEESS...", "...SSSSPPSSSS...", "...SHHHHHHHHS...", "....HHSMMSHH....", "......SSSS......", "...WWRRRRRRWW...", "..WWWWRRRRWWWW..", "..WWWKWWWWKWWW.."],
    },
    Sprite {
        name: "sloane",
        eye_socket: 'S',
        colors: &[('T', 0xb08a5b), ('D', 0x8a693f), ('K', 0x2b2623), ('S', 0xd9a47c), ('H', 0x3d2a22), ('M', 0xb14a46), ('W', 0xefe9dc), ('E', 0x1c1712)],
        rows: &["................", "....TTTTTTTT....", "...TTTTDDTTTT...", "...TTTTTTTTTT...", "...KKKKKKKKKK...", ".TTTTTTTTTTTTTT.", "..HDSSSSSSSSDH..", "..HSSEESSEESSH..", "..HSSEESSEESSH..", "..HSSSSSSSSSSH..", "..HSSSSMMSSSSH..", "..HHSSSSSSSSHH..", "..T...SSSS...T..", "..TTTTWSSWTTTT..", ".TTTTTTKKTTTTTT.", ".TTTTTTKKTTTTTT."],
    },
    Sprite {
        name: "ace",
        eye_socket: 'S',
        colors: &[('L', 0x7a4f33), ('K', 0x3a2a20), ('B', 0x8fd0e8), ('S', 0xeec09a), ('M', 0xa55248), ('R', 0xd9534a), ('E', 0x1c1712)],
        rows: &["................", "....LLLLLLLL....", "...LLLLLLLLLL...", "..LKKKKLLKKKKL..", "..LKBBKKKKBBKL..", "..LKKKKLLKKKKL..", "..LLSSSSSSSSLL..", "..LLSEESSEESLL..", "..LLSEESSEESLL..", "..LLSSSSSSSSLL..", "..LLSSMMMMSSLL..", "...L.SSSSSS.L...", "....RRRRRRRR....", "...LRRRRRRRRL...", "..LLLLLLRRLLLL..", "..LLLLLLRRLLLL.."],
    },
    Sprite {
        name: "reine",
        eye_socket: 'S',
        colors: &[('Y', 0xe9bd4c), ('R', 0xc8433f), ('B', 0x5fa8d8), ('H', 0x2a1d1c), ('S', 0x8d5a3c), ('M', 0xc4574f), ('P', 0x6f4aa0), ('W', 0xefe9dc), ('E', 0x1c1712)],
        rows: &["................", "...Y..Y..Y..Y...", "...YY.YYYY.YY...", "...YYYYYYYYYY...", "...YRYYBBYYRY...", "..HHHHHHHHHHHH..", "..HHSSSSSSSSHH..", "..HSSEESSEESSH..", "..HSSEESSEESSH..", "..HSSSSSSSSSSH..", "..HSSSMMMMSSSH..", "..HHSSSSSSSSHH..", "..HH..SSSS..HH..", "...PPPYYYYPPP...", "..PPPPPRRPPPPP..", "..WWPPPPPPPPWW.."],
    },
    Sprite {
        name: "kenji",
        eye_socket: 'S',
        colors: &[('Y', 0xe3b34a), ('R', 0xa8322f), ('K', 0x2f2d33), ('S', 0xeac19b), ('W', 0xefe9dc), ('E', 0x1c1712)],
        rows: &["..Y..........Y..", "..YY........YY..", "...YYY.YY.YYY...", "....RRYYYYRR....", "...RRRRYYRRRR...", "..RRRRRRRRRRRR..", ".RRKKKKKKKKKKRR.", "RR.SSEESSEESS.RR", "RR.SSEESSEESS.RR", "KK.SSSSSSSSSS.KK", "...KKKKKKKKKK...", "....KKWWWWKK....", "......KKKK......", "..RRRKKKKKKRRR..", ".RRRRKYYYYKRRRR.", ".KKKKKKKKKKKKKK."],
    },
    Sprite {
        name: "coral",
        eye_socket: 'S',
        colors: &[('C', 0xc98d46), ('D', 0x8b5b2a), ('G', 0x24485a), ('W', 0xbfe6f2), ('S', 0xe8b896), ('M', 0xa8524a), ('B', 0xc9b48a), ('E', 0x1c1712)],
        rows: &["......CCCC......", "....CCCCCCCC....", "..CCCCCCCCCCCC..", ".CCCDDDDDDDDCCC.", ".CCDGGGGGGGGDCC.", "CCDGGGGGGGGWGDCC", "CCDGSSSSSSSSGDCC", "DCDGSEESSEESGDCD", "DCDGSEESSEESGDCD", "CCDGSSSSSSSSGDCC", "CCDGSSSMMSSSGDCC", ".CCDGGGGGGGGDCC.", ".CCCDDDDDDDDCCC.", "..DDDDDDDDDDDD..", ".BBBBBBDDBBBBBB.", ".BBBBBBBBBBBBBB."],
    },
    Sprite {
        name: "dusty",
        eye_socket: 'S',
        colors: &[('T', 0xa8763f), ('K', 0x4a2f1c), ('S', 0xd79a6f), ('H', 0x8a8178), ('M', 0x8c4a3a), ('R', 0xb8433b), ('B', 0x4a5a70), ('Y', 0xecc255), ('E', 0x1c1712)],
        rows: &["................", ".....TT..TT.....", "....TTTTTTTT....", "....TTTTTTTT....", "T...KKKKKKKK...T", "TTTTTTTTTTTTTTTT", ".TTTSSSSSSSSTTT.", "...SSEESSEESS...", "...SSEESSEESS...", "...SSSSSSSSSS...", "...SHHHHHHHHS...", "....HSSMMSSH....", "......SSSS......", "...RRRRRRRRRR...", "..BBBRRRRBBYBB..", "..BBBBRRBBYYYB.."],
    },
    Sprite {
        name: "nile",
        eye_socket: 'S',
        colors: &[('Y', 0xe6b845), ('B', 0x2f5fa0), ('G', 0x3fa88c), ('S', 0xb87a4e), ('M', 0x7e3f30), ('E', 0x1c1712)],
        rows: &["................", "....YYYGGYYY....", "...BBBBGGBBBB...", "..YYYYYYYYYYYY..", "..BBBBBBBBBBBB..", ".YYYYYYYYYYYYYY.", ".BBBSSSSSSSSBBB.", ".YYSSEESSEESSYY.", ".BBSSEESSEESSBB.", ".YYSSSSSSSSSSYY.", ".BBBSSSMMSSSBBB.", ".YYY.SSSSSS.YYY.", ".BBB...YY...BBB.", ".YYYSSSYYSSSYYY.", "..BSGBGBGBGBSB..", "..SSSGBGBGBSSS.."],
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

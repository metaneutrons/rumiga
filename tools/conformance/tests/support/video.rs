use rumiga_conformance::denise::{HEIGHT, WIDTH, field};

pub fn check(fixture: &str, programs: impl Iterator<Item = (&'static str, &'static str)>) {
    let mut lines = fixture.lines();
    for (name, program) in programs {
        assert_eq!(lines.next(), Some(name));
        let actual = field(program);
        let mut y = 0;
        while y < HEIGHT {
            let mut runs = lines.next().unwrap().split_whitespace();
            let count = runs.next().unwrap().parse::<usize>().unwrap();
            assert!(count > 0 && y + count <= HEIGHT);
            let mut row = Vec::new();
            for run in runs {
                let (length, value) = run.split_once(':').unwrap();
                row.extend(std::iter::repeat_n(
                    u16::from_str_radix(value, 16).unwrap(),
                    length.parse().unwrap(),
                ));
            }
            assert_eq!(row.len(), WIDTH);
            for _ in 0..count {
                for (x, &pixel) in row.iter().enumerate() {
                    assert_eq!(actual[y * WIDTH + x], pixel, "{name} VPOS {} x={x}", y + 26);
                }
                y += 1;
            }
        }
    }
    assert_eq!(lines.next(), None);
}

//! Compare accepted RAM writes in order. A shortened block never shifts the following block.
use super::TextSource;
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Word {
    tick: u64,
    address: u64,
    data: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Header {
    tick: u64,
    track: u64,
    programmed: u64,
    address: u64,
}

struct DmaBlock {
    header: Header,
    words: Vec<Word>,
}

struct DmaBlocks {
    lines: TextSource,
    header: Option<Header>,
    words: Vec<Word>,
}

impl DmaBlocks {
    const fn new(lines: TextSource) -> Self {
        Self {
            lines,
            header: None,
            words: Vec::new(),
        }
    }

    fn next_block(&mut self) -> Result<Option<DmaBlock>, String> {
        while let Some(line) = self.lines.next_line()? {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            match fields.first().copied() {
                Some("START") if fields.len() == 5 => {
                    let header = Header {
                        tick: decimal(fields[1], &line)?,
                        track: decimal(fields[2], &line)?,
                        programmed: decimal(fields[3], &line)?,
                        address: hexadecimal(fields[4], &line)?,
                    };
                    if let Some(previous) = self.header.replace(header) {
                        let words = std::mem::take(&mut self.words);
                        return Ok(Some(DmaBlock {
                            header: previous,
                            words,
                        }));
                    }
                }
                Some("START") => return Err(format!("Bad DMA start {line}")),
                Some("RAM") if self.header.is_some() => {
                    self.words.push(Word::parse(&fields, &line)?);
                }
                _ => return Err(format!("Unexpected DMA sample {line}")),
            }
        }
        Ok(self.header.take().map(|header| DmaBlock {
            header,
            words: std::mem::take(&mut self.words),
        }))
    }
}

fn decimal(value: &str, line: &str) -> Result<u64, String> {
    value
        .parse::<u64>()
        .map_err(|_| format!("Bad DMA sample {line}"))
}

fn hexadecimal(value: &str, line: &str) -> Result<u64, String> {
    u64::from_str_radix(value, 16).map_err(|_| format!("Bad DMA sample {line}"))
}

fn input_lines(data: &Value, key: &str) -> Result<TextSource, String> {
    TextSource::from_value(data.get(key).ok_or_else(|| format!("Missing {key}"))?)
}

pub fn compare_blocks(data: &Value) -> Result<Value, String> {
    let name = crate::text(data, "name")?;
    let mut expected = DmaBlocks::new(input_lines(data, "expected")?);
    let mut actual = DmaBlocks::new(input_lines(data, "actual")?);
    let mut exact = 0_u64;
    let mut total = 0_u64;
    let mut paired = 0_u64;
    let mut starts = 0_u64;
    let mut targets = 0_u64;
    let mut lengths = 0_u64;
    let mut misses = [0_u64; 3];
    loop {
        let reference = expected.next_block()?;
        let candidate = actual.next_block()?;
        if reference.is_none() && candidate.is_none() {
            break;
        }
        total += 1;
        let (reference, candidate) = match (reference, candidate) {
            (Some(reference), Some(candidate)) => (reference, candidate),
            (None, Some(_)) => {
                println!("{name} unpaired block {total} missing {name}");
                continue;
            }
            (Some(_), None) => {
                println!("{name} unpaired block {total} missing candidate");
                continue;
            }
            (None, None) => unreachable!("both blocks were checked above"),
        };
        starts += u64::from(reference.header.tick == candidate.header.tick);
        targets += u64::from(
            reference.header.track == candidate.header.track
                && reference.header.programmed == candidate.header.programmed
                && reference.header.address == candidate.header.address,
        );
        lengths += u64::from(reference.words.len() == candidate.words.len());
        paired += reference.words.len().min(candidate.words.len()) as u64;
        if reference.header == candidate.header && reference.words == candidate.words {
            exact += 1;
            continue;
        }
        if reference.header != candidate.header {
            println!(
                "{name} block {total} start {:?} candidate {:?}",
                header_tuple(reference.header),
                header_tuple(candidate.header)
            );
        }
        if reference.words.len() != candidate.words.len() {
            println!(
                "{name} block {total} writes {} candidate {}",
                reference.words.len(),
                candidate.words.len()
            );
        }
        let labels = ["tick", "address", "data"];
        for (column, label) in labels.iter().enumerate() {
            let mut first = None;
            let mut count = 0_u64;
            for (index, (left, right)) in reference.words.iter().zip(&candidate.words).enumerate() {
                let (left, right) = match column {
                    0 => (left.tick, right.tick),
                    1 => (left.address, right.address),
                    _ => (u64::from(left.data), u64::from(right.data)),
                };
                if left != right {
                    count += 1;
                    if first.is_none() {
                        first = Some((index + 1, left, right));
                    }
                }
            }
            if count != 0 {
                misses[column] += count;
                if let Some(first) = first {
                    println!(
                        "{name} block {total} {label} {count} first (word, ref, candidate) {first:?}"
                    );
                }
            }
        }
    }
    if total == 0 {
        return Err("Missing DMA blocks".into());
    }
    println!(
        "{name} exact blocks {exact} of {total} matching start ticks, track/length/destination, retired lengths {starts} {targets} {lengths} paired writes {paired} tick/address/data differences {} {} {}",
        misses[0], misses[1], misses[2]
    );
    Ok(json!(exact != total))
}

const fn header_tuple(header: Header) -> (u64, u64, u64, u64) {
    (header.tick, header.track, header.programmed, header.address)
}

pub fn read_blocks(data: &Value) -> Result<Value, String> {
    let mut blocks = DmaBlocks::new(input_lines(data, "lines")?);
    let mut result = Vec::new();
    while let Some(block) = blocks.next_block()? {
        result.push(json!([
            [
                block.header.tick,
                block.header.track,
                block.header.programmed,
                block.header.address
            ],
            block
                .words
                .iter()
                .map(|word| json!([word.tick, word.address, word.data]))
                .collect::<Vec<_>>()
        ]));
    }
    Ok(json!(result))
}

pub fn first_words(data: &Value) -> Result<Value, String> {
    let words = first_transfer(data, "lines")?;
    Ok(json!(
        words
            .iter()
            .map(|word| format!("RAM {} {:x} {:04x}", word.tick, word.address, word.data))
            .collect::<Vec<_>>()
    ))
}

pub fn first_read(data: &Value) -> Result<Value, String> {
    let log = crate::text(data, "log")?;
    let expected = "disk 1 tick 97757880 field 172 Some(Read) words 7358 address 6b14 track 0";
    let actual = log.lines().find(|line| line.starts_with("disk "));
    if actual == Some(expected) {
        println!("WinUAE first DMA start EXACT {expected}");
        Ok(json!(false))
    } else {
        println!(
            "WinUAE first DMA start DIFFERENT {expected} candidate {}",
            actual.unwrap_or("END")
        );
        Ok(json!(true))
    }
}

impl Word {
    fn parse(fields: &[&str], line: &str) -> Result<Self, String> {
        let ["RAM", tick, address, word] = fields else {
            return Err(format!("Bad DMA sample {line}"));
        };
        if word.len() != 4 {
            return Err(format!("Bad DMA data {line}"));
        }
        Ok(Self {
            tick: decimal(tick, line)?,
            address: hexadecimal(address, line)?,
            data: u16::from_str_radix(word, 16).map_err(|_| format!("Bad DMA data {line}"))?,
        })
    }
}

fn first_transfer(data: &Value, key: &str) -> Result<Vec<Word>, String> {
    let mut blocks = DmaBlocks::new(input_lines(data, key)?);
    Ok(blocks
        .next_block()?
        .map_or_else(Vec::new, |block| block.words))
}

pub fn compare_first_block(data: &Value) -> Result<Value, String> {
    let expected = first_transfer(data, "expected")?;
    let actual = first_transfer(data, "actual")?;
    Ok(json!(compare_words(&expected, &actual)))
}

pub fn compare_read(data: &Value) -> Result<Value, String> {
    let samples = |key| -> Result<Vec<Word>, String> {
        crate::array(data, key)?
            .iter()
            .map(|line| {
                let line = line.as_str().ok_or("Bad DMA sample")?;
                Word::parse(&line.split_whitespace().collect::<Vec<_>>(), line)
            })
            .collect()
    };
    Ok(json!(compare_words(
        &samples("expected")?,
        &samples("actual")?
    )))
}

fn compare_words(expected: &[Word], actual: &[Word]) -> bool {
    let bus = |words: &[Word]| {
        words
            .iter()
            .map(|word| format!("RAM {} {:x}", word.tick, word.address))
            .collect::<Vec<_>>()
    };
    let data = |words: &[Word]| {
        words
            .iter()
            .map(|word| format!("{:04x}", word.data))
            .collect::<Vec<_>>()
    };
    let bus_difference = compare_column("RAM", &bus(expected), &bus(actual));
    let data_difference = compare_column("data", &data(expected), &data(actual));
    if data_difference && expected.len() == actual.len() && expected.len() >= 2 {
        let bits = expected.len() * 16 - 1;
        if one_bit_offset(actual, expected) {
            println!("candidate leads with one extra bit, {bits} overlapping bits match");
        }
        if one_bit_offset(expected, actual) {
            println!("reference leads with one extra bit, {bits} overlapping bits match");
        }
    }
    bus_difference || data_difference
}

fn compare_column(label: &str, expected: &[String], actual: &[String]) -> bool {
    let common = expected.len().min(actual.len());
    let differences = expected
        .iter()
        .take(common)
        .zip(actual.iter().take(common))
        .filter(|(left, right)| left != right)
        .count();
    if differences == 0 && expected.len() == actual.len() {
        println!("WinUAE first DMA {label} EXACT {common}");
        return false;
    }
    let index = (0..common)
        .find(|&index| expected[index] != actual[index])
        .unwrap_or(common);
    println!(
        "WinUAE first DMA {label} DIFFERENT word {} {} candidate {} mismatched pairs {differences} of {common} lengths {} {}",
        index + 1,
        expected.get(index).map_or("END", String::as_str),
        actual.get(index).map_or("END", String::as_str),
        expected.len(),
        actual.len()
    );
    true
}

fn one_bit_offset(left: &[Word], right: &[Word]) -> bool {
    (0..left.len() * 16 - 1).all(|offset| {
        let left_bit = left[(offset + 1) / 16].data & (1 << (15 - (offset + 1) % 16)) != 0;
        let right_bit = right[offset / 16].data & (1 << (15 - offset % 16)) != 0;
        left_bit == right_bit
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn word_alignment_is_diagnostic_only() {
        let data = json!({"expected":["START 1 0 2 1000","RAM 10 1000 8001","RAM 20 1002 4489"],"actual":["START 1 0 2 1000","RAM 10 1000 c000","RAM 20 1002 a244"]});
        assert!(one_bit_offset(
            &first_transfer(&data, "actual").unwrap(),
            &first_transfer(&data, "expected").unwrap()
        ));
        assert_eq!(compare_first_block(&data).unwrap(), json!(true));
    }

    #[test]
    fn dma_blocks_keep_boundaries_and_retired_lengths() {
        let lines = json!([
            "START 10 0 2 1000",
            "RAM 20 1000 aaaa",
            "START 30 1 2 1000",
            "RAM 40 1000 aaaa",
            "RAM 50 1002 5555",
        ]);
        let mut blocks = DmaBlocks::new(TextSource::from_value(&lines).unwrap());
        assert_eq!(blocks.next_block().unwrap().unwrap().words.len(), 1);
        assert_eq!(blocks.next_block().unwrap().unwrap().words.len(), 2);
        assert!(blocks.next_block().unwrap().is_none());
    }
}

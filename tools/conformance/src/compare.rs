#[derive(Debug, PartialEq, Eq)]
pub enum Verdict<'a, T> {
    Unobserved,
    Exact,
    Different {
        index: usize,
        last_equal: Option<&'a T>,
        expected: Option<&'a T>,
        actual: Option<&'a T>,
    },
}

/// Compare at the declared origin. Never resynchronize after missing events.
#[must_use]
pub fn compare<'a, T: PartialEq>(expected: &'a [T], actual: &'a [T]) -> Verdict<'a, T> {
    let index = expected
        .iter()
        .zip(actual)
        .take_while(|(a, b)| a == b)
        .count();
    if index == expected.len() && index == actual.len() {
        return if index == 0 {
            Verdict::Unobserved
        } else {
            Verdict::Exact
        };
    }
    Verdict::Different {
        index,
        last_equal: index.checked_sub(1).map(|i| &expected[i]),
        expected: expected.get(index),
        actual: actual.get(index),
    }
}

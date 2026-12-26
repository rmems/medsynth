//! Fictional reference contract for the future paired evaluator in #12.
//! Evidence labels are supplied by the fixture, independently of answer keys.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Support {
    Supported,
    Unsupported,
}

#[derive(Clone, Copy)]
struct Prediction {
    id: &'static str,
    answer: &'static str,
    support: Support,
}

// All cases refer to imaginary tiles and contain no external reference text.
const REFERENCES: [(&str, &str); 4] = [
    ("amber-tile", "circle"),
    ("blue-tile", "square"),
    ("green-tile", "star"),
    ("violet-tile", "diamond"),
];

const PREDICTIONS: [Prediction; 3] = [
    Prediction {
        id: "amber-tile",
        answer: "circle",
        support: Support::Supported,
    },
    // Its stated premise is supported, but the selected answer is wrong.
    Prediction {
        id: "blue-tile",
        answer: "triangle",
        support: Support::Supported,
    },
    Prediction {
        id: "green-tile",
        answer: "star",
        support: Support::Unsupported,
    },
];

#[test]
fn fictional_reference_outcomes_and_denominators() {
    let outcomes = REFERENCES.map(|(id, key)| {
        PREDICTIONS
            .iter()
            .find(|prediction| prediction.id == id)
            .map(|prediction| (prediction.answer == key, prediction.support))
    });

    assert_eq!(
        outcomes,
        [
            Some((true, Support::Supported)),
            Some((false, Support::Supported)),
            Some((true, Support::Unsupported)),
            None,
        ],
    );

    let present = outcomes.iter().flatten();
    let correct = present.clone().filter(|(correct, _)| *correct).count();
    let supported = present
        .clone()
        .filter(|(_, support)| *support == Support::Supported)
        .count();

    // Missing predictions contribute to the expected-case denominator.
    assert_eq!((correct, REFERENCES.len()), (2, 4));
    // Evidence support rates use only returned predictions.
    assert_eq!((supported, present.count()), (2, 3));
    assert_eq!(outcomes.iter().filter(|result| result.is_none()).count(), 1);
}

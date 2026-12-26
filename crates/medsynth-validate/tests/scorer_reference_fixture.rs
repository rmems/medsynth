//! Fictional reference contract for the future paired evaluator in #12.
//! Evidence labels are supplied by the fixture, independently of answer keys.

use std::collections::HashMap;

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

// Fictional 32-byte digest for the frozen tile reference set.
const RELEASE_DIGEST: [u8; 32] = [0x42; 32];
type Outcomes = [Option<(bool, Support)>; REFERENCES.len()];

#[derive(Debug, Eq, PartialEq)]
enum FixtureError {
    ReleaseMismatch,
    DuplicateId(&'static str),
}

fn score_fixture(
    prediction_release_digest: [u8; 32],
    predictions: &[Prediction],
) -> Result<Outcomes, FixtureError> {
    if prediction_release_digest != RELEASE_DIGEST {
        return Err(FixtureError::ReleaseMismatch);
    }
    let mut by_id = HashMap::new();
    for prediction in predictions {
        if by_id.insert(prediction.id, prediction).is_some() {
            return Err(FixtureError::DuplicateId(prediction.id));
        }
    }

    Ok(REFERENCES.map(|(id, key)| {
        by_id
            .get(id)
            .map(|prediction| (prediction.answer == key, prediction.support))
    }))
}

#[test]
fn rejects_repeated_ids_even_when_answers_agree() {
    for answer in ["circle", "square"] {
        let mut predictions = PREDICTIONS.to_vec();
        predictions.push(Prediction {
            answer,
            ..PREDICTIONS[0]
        });
        assert_eq!(
            score_fixture(RELEASE_DIGEST, &predictions),
            Err(FixtureError::DuplicateId("amber-tile")),
        );
    }
}

#[test]
fn rejects_a_different_release_with_matching_prediction_ids() {
    let mut other_digest = RELEASE_DIGEST;
    other_digest[31] ^= 1;
    assert_eq!(
        score_fixture(other_digest, &PREDICTIONS),
        Err(FixtureError::ReleaseMismatch),
    );
}

#[test]
fn fictional_reference_outcomes_and_denominators() {
    let outcomes = score_fixture(RELEASE_DIGEST, &PREDICTIONS).unwrap();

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

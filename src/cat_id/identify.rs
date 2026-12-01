//! Which cat is in a crop: nearest neighbours in the gallery of labelled crops.
//!
//! The gallery is every labelled sighting that can stand for one class: one
//! crop labelled with one name (that cat), or any crop labelled «No es un
//! gato» (the detector's false positives). A crop is scored against each
//! class by the mean cosine similarity of its [`TOP_K`] closest examples;
//! the best class wins when it has at least [`MIN_EXAMPLES`] examples and
//! beats the runner-up by `BMO_CAT_ID_MIN_MARGIN` (0.03 by default). New
//! labels count at once: nothing is retrained.
//!
//! Embeddings are computed once per crop and cached beside it
//! (`cat-<n>.jpg.emb`, little-endian f32).

use std::{collections::BTreeMap, path::PathBuf};

use super::{
    archive::{CatArchive, CatLabel, Event, StoredGuess},
    embedder::Embedder,
};

/// Closest examples averaged per class.
pub const TOP_K: usize = 3;
/// Examples a class needs before it can be guessed.
pub const MIN_EXAMPLES: usize = 3;
/// Environment variable with the minimum lead over the runner-up.
pub const MIN_MARGIN_ENV: &str = "BMO_CAT_ID_MIN_MARGIN";
const DEFAULT_MIN_MARGIN: f32 = 0.03;

/// What a crop can be.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// This cat.
    Cat(String),
    /// Not a cat (a false detection).
    NotACat,
}

/// One labelled example.
#[derive(Clone, Debug)]
pub struct Example {
    /// Its class.
    pub class: Class,
    /// Its normalised embedding.
    pub embedding: Vec<f32>,
}

/// The classifier's answer for one crop.
#[derive(Clone, Debug, PartialEq)]
pub struct Guess {
    /// Best class.
    pub class: Class,
    /// Its score (mean similarity of its closest examples).
    pub score: f32,
    /// Lead over the second-best class.
    pub margin: f32,
    /// Whether the lead is big enough to tell the user.
    pub confident: bool,
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Classify `query` against `gallery`. `None` when fewer than two classes
/// have [`MIN_EXAMPLES`] examples: there is nothing to tell apart yet.
pub fn classify(query: &[f32], gallery: &[Example], min_margin: f32) -> Option<Guess> {
    let mut by_class: BTreeMap<&Class, Vec<f32>> = BTreeMap::new();
    for example in gallery.iter().filter(|e| e.embedding.len() == query.len()) {
        by_class
            .entry(&example.class)
            .or_default()
            .push(dot(query, &example.embedding));
    }
    let mut scores: Vec<(&Class, f32)> = by_class
        .into_iter()
        .filter(|(_, sims)| sims.len() >= MIN_EXAMPLES)
        .map(|(class, mut sims)| {
            sims.sort_by(|a, b| b.total_cmp(a));
            let top = &sims[..sims.len().min(TOP_K)];
            (class, top.iter().sum::<f32>() / top.len() as f32)
        })
        .collect();
    if scores.len() < 2 {
        return None;
    }
    scores.sort_by(|a, b| b.1.total_cmp(&a.1));
    let margin = scores[0].1 - scores[1].1;
    Some(Guess {
        class: scores[0].0.clone(),
        score: scores[0].1,
        margin,
        confident: margin >= min_margin,
    })
}

/// Minimum margin from `BMO_CAT_ID_MIN_MARGIN`.
pub fn min_margin() -> f32 {
    std::env::var(MIN_MARGIN_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<f32>().ok())
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(DEFAULT_MIN_MARGIN)
}

/// The classes a labelled sighting's crops stand for (empty when ambiguous).
fn example_classes(sighting: &Event) -> Vec<(String, Class)> {
    let Some(labelling) = sighting.label() else {
        return Vec::new();
    };
    match &labelling.label {
        CatLabel::NotACat => sighting
            .crops
            .iter()
            .map(|crop| (crop.file.clone(), Class::NotACat))
            .collect(),
        CatLabel::Cats { names } if names.len() == 1 && sighting.crops.len() == 1 => {
            vec![(sighting.crops[0].file.clone(), Class::Cat(names[0].clone()))]
        }
        CatLabel::Cats { .. } => Vec::new(),
    }
}

/// Embeddings of these crops of a sighting, from the cache or the worker.
fn embeddings(
    archive: &CatArchive,
    embedder: &Embedder,
    id: &str,
    files: &[String],
) -> anyhow::Result<Vec<Vec<f32>>> {
    let mut vectors: Vec<Option<Vec<f32>>> = files
        .iter()
        .map(|file| archive.embedding(id, file))
        .collect();
    let missing: Vec<usize> = (0..files.len()).filter(|&i| vectors[i].is_none()).collect();
    if !missing.is_empty() {
        let paths: Vec<PathBuf> = missing
            .iter()
            .filter_map(|&i| archive.image_path(id, &files[i]))
            .collect();
        anyhow::ensure!(paths.len() == missing.len(), "crop image missing in {id}");
        for (&i, vector) in missing.iter().zip(embedder.embed(&paths)?) {
            if let Err(error) = archive.save_embedding(id, &files[i], &vector) {
                tracing::warn!(%error, id, "could not cache a cat embedding");
            }
            vectors[i] = Some(vector);
        }
    }
    Ok(vectors.into_iter().flatten().collect())
}

/// The gallery of labelled examples (embedding what isn't cached yet).
pub fn gallery(archive: &CatArchive, embedder: &Embedder) -> anyhow::Result<Vec<Example>> {
    let mut examples = Vec::new();
    for sighting in archive.list(usize::MAX)? {
        let classes = example_classes(&sighting);
        if classes.is_empty() {
            continue;
        }
        let files: Vec<String> = classes.iter().map(|(file, _)| file.clone()).collect();
        match embeddings(archive, embedder, &sighting.id, &files) {
            Ok(vectors) => examples.extend(
                classes
                    .into_iter()
                    .zip(vectors)
                    .map(|((_, class), embedding)| Example { class, embedding }),
            ),
            Err(error) => {
                tracing::warn!(%error, id = %sighting.id, "labelled sighting left out of the gallery")
            }
        }
    }
    Ok(examples)
}

/// Guess every crop of sighting `id` (blocking: embeds with the worker) and
/// store the answer on the sighting for the litter-box log.
pub fn identify(
    archive: &CatArchive,
    embedder: &Embedder,
    id: &str,
) -> anyhow::Result<Vec<Option<Guess>>> {
    let gallery = gallery(archive, embedder)?;
    identify_with(archive, embedder, &gallery, id)
}

/// [`identify`] against a gallery built once for several sightings.
pub fn identify_with(
    archive: &CatArchive,
    embedder: &Embedder,
    gallery: &[Example],
    id: &str,
) -> anyhow::Result<Vec<Option<Guess>>> {
    let sighting = archive
        .get(id)?
        .ok_or_else(|| anyhow::anyhow!("sighting {id} not found"))?;
    let files: Vec<String> = sighting
        .crops
        .iter()
        .map(|crop| crop.file.clone())
        .collect();
    let queries = embeddings(archive, embedder, id, &files)?;
    let margin = min_margin();
    let guesses: Vec<Option<Guess>> = queries
        .iter()
        .map(|query| classify(query, gallery, margin))
        .collect();
    if let Some(stored) = stored_guess(&guesses) {
        if let Err(error) = archive.set_guess(id, stored) {
            tracing::warn!(%error, id, "could not store the cat guess");
        }
    }
    Ok(guesses)
}

/// What to keep of a sighting's guesses: `None` when there was no guess.
pub fn stored_guess(guesses: &[Option<Guess>]) -> Option<StoredGuess> {
    if guesses.is_empty() || guesses.iter().any(Option::is_none) {
        return None;
    }
    let confident = guesses.iter().flatten().all(|guess| guess.confident);
    let mut names: Vec<String> = guesses
        .iter()
        .flatten()
        .filter_map(|guess| match &guess.class {
            Class::Cat(name) => Some(name.clone()),
            Class::NotACat => None,
        })
        .collect();
    names.sort();
    names.dedup();
    Some(StoredGuess {
        names,
        confident,
        at: chrono::Utc::now(),
    })
}

/// Whether every crop is confidently «No es un gato»: the alert can stay quiet.
pub fn surely_not_a_cat(guesses: &[Option<Guess>]) -> bool {
    !guesses.is_empty()
        && guesses
            .iter()
            .all(|guess| guess.as_ref().is_some_and(|g| g.confident && g.class == Class::NotACat))
}

/// One line for the alert caption from the crops' guesses, when confident.
pub fn caption_line(guesses: &[Option<Guess>]) -> Option<String> {
    let confident: Vec<&Guess> = guesses
        .iter()
        .flatten()
        .filter(|guess| guess.confident)
        .collect();
    if confident.is_empty() || confident.len() != guesses.len() {
        return None;
    }
    let mut names: Vec<&str> = confident
        .iter()
        .filter_map(|guess| match &guess.class {
            Class::Cat(name) => Some(name.as_str()),
            Class::NotACat => None,
        })
        .collect();
    names.dedup();
    Some(match names.as_slice() {
        [] => "🔎 Creo que no es un gato.".to_string(),
        [one] => format!("🔎 Creo que es {one}."),
        [init @ .., last] => format!("🔎 Creo que son {} y {last}.", init.join(", ")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(values: &[f32]) -> Vec<f32> {
        let norm = values.iter().map(|v| v * v).sum::<f32>().sqrt();
        values.iter().map(|v| v / norm).collect()
    }

    fn examples(class: Class, around: &[f32], n: usize) -> Vec<Example> {
        (0..n)
            .map(|i| {
                let mut v = around.to_vec();
                v[2] += i as f32 * 0.05;
                Example {
                    class: class.clone(),
                    embedding: unit(&v),
                }
            })
            .collect()
    }

    fn gallery() -> Vec<Example> {
        let mut gallery = examples(Class::Cat("Luna".into()), &[1.0, 0.1, 0.0], 4);
        gallery.extend(examples(Class::Cat("Nube".into()), &[0.1, 1.0, 0.0], 4));
        gallery
    }

    #[test]
    fn nearest_class_wins() {
        let guess = classify(&unit(&[0.9, 0.2, 0.05]), &gallery(), 0.03).expect("guess");
        assert_eq!(guess.class, Class::Cat("Luna".into()));
        assert!(guess.confident && guess.margin > 0.3);
    }

    #[test]
    fn a_tie_is_not_confident() {
        let guess = classify(&unit(&[1.0, 1.0, 0.0]), &gallery(), 0.03).expect("guess");
        assert!(!guess.confident);
    }

    #[test]
    fn needs_two_classes_with_enough_examples() {
        let mut few = examples(Class::Cat("Luna".into()), &[1.0, 0.1, 0.0], 4);
        few.extend(examples(
            Class::Cat("Nube".into()),
            &[0.1, 1.0, 0.0],
            MIN_EXAMPLES - 1,
        ));
        assert_eq!(classify(&unit(&[1.0, 0.0, 0.0]), &few, 0.03), None);
        assert_eq!(classify(&unit(&[1.0, 0.0, 0.0]), &[], 0.03), None);
    }

    #[test]
    fn caption_only_when_every_crop_is_confident() {
        let guess = |class: Class, confident| {
            Some(Guess {
                class,
                score: 0.9,
                margin: 0.1,
                confident,
            })
        };
        let luna = Class::Cat("Luna".into());
        let nube = Class::Cat("Nube".into());
        assert_eq!(
            caption_line(&[guess(luna.clone(), true)]).as_deref(),
            Some("🔎 Creo que es Luna.")
        );
        assert_eq!(
            caption_line(&[guess(luna.clone(), true), guess(nube, true)]).as_deref(),
            Some("🔎 Creo que son Luna y Nube.")
        );
        assert_eq!(
            caption_line(&[guess(Class::NotACat, true)]).as_deref(),
            Some("🔎 Creo que no es un gato.")
        );
        assert_eq!(caption_line(&[guess(luna.clone(), false)]), None);
        assert_eq!(caption_line(&[guess(luna, true), None]), None);
        assert_eq!(caption_line(&[]), None);
    }

    #[test]
    fn quiet_only_when_every_crop_is_surely_not_a_cat() {
        let guess = |class: Class, confident| {
            Some(Guess {
                class,
                score: 0.9,
                margin: 0.1,
                confident,
            })
        };
        assert!(surely_not_a_cat(&[guess(Class::NotACat, true)]));
        assert!(!surely_not_a_cat(&[guess(Class::NotACat, false)]));
        assert!(!surely_not_a_cat(&[
            guess(Class::NotACat, true),
            guess(Class::Cat("Luna".into()), true)
        ]));
        assert!(!surely_not_a_cat(&[guess(Class::NotACat, true), None]));
        assert!(!surely_not_a_cat(&[]));
    }
}

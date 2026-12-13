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
    archive::{CatArchive, CatLabel, Event, EventType, StoredGuess, TagSource},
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
    /// Not a cat (a false detection); for a person detection, nobody.
    NotACat,
    /// A person (only in the gallery of person detections).
    Person,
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
    gallery_of(archive, embedder, example_classes)
}

/// The examples `classes` finds in the archive's reviewed events.
fn gallery_of(
    archive: &CatArchive,
    embedder: &Embedder,
    classes_of: fn(&Event) -> Vec<(String, Class)>,
) -> anyhow::Result<Vec<Example>> {
    let mut examples = Vec::new();
    for sighting in archive.list(usize::MAX)? {
        let classes = classes_of(&sighting);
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

/// Whether the cat identifier should look at an event again: nobody
/// reviewed it, it has crops, and it is not a person the detector saw (the
/// cat identifier has no say in those, see [`Event::apply_guess`]).
pub fn needs_identifying(event: &Event) -> bool {
    event.review.is_none()
        && event.kind != EventType::Person
        && !event.is_person_detection()
        && !event.crops.is_empty()
}

/// Whether the person identifier should look at an event: an unreviewed
/// person detection with its crop.
pub fn needs_person_check(event: &Event) -> bool {
    event.review.is_none() && event.is_person_detection() && !event.crops.is_empty()
}

/// Whether the identifier is sure which pets are in an unreviewed event.
pub fn recognised(event: &Event) -> bool {
    event.review.is_none()
        && event.kind == EventType::Pet
        && !event.tags.is_empty()
        && event
            .tags
            .iter()
            .all(|tag| matches!(tag.source, TagSource::Identifier { confident: true }))
}

/// Whether the person identifier is sure an unreviewed person detection
/// shows nobody ([`Event::apply_person_guess`]).
pub fn surely_nobody(event: &Event) -> bool {
    event.review.is_none() && event.is_person_detection() && event.kind == EventType::Movement
}

/// What [`reidentify_pending`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Reidentified {
    /// Unreviewed events looked at again.
    pub checked: usize,
    /// Of those, how many got an answer (none do while the galleries are
    /// too small to guess anything).
    pub guessed: usize,
    /// Events the identifier was not sure about before and now is sure who
    /// is in them.
    pub recognised: usize,
    /// Person detections it now is sure show nobody.
    pub nobody: usize,
    /// Events whose type or tags are not what they were before.
    pub changed: usize,
}

/// Whether two versions of an event say the same about what it shows.
fn same_opinion(before: &Event, after: &Event) -> bool {
    before.kind == after.kind
        && before.tags.len() == after.tags.len()
        && before
            .tags
            .iter()
            .zip(&after.tags)
            .all(|(a, b)| a.name == b.name && a.source == b.source)
}

/// Whether `gallery` has at least two classes with enough examples for
/// [`classify`] to answer anything.
fn can_guess(gallery: &[Example]) -> bool {
    let mut counts: BTreeMap<&Class, usize> = BTreeMap::new();
    for example in gallery {
        *counts.entry(&example.class).or_default() += 1;
    }
    counts.values().filter(|&&count| count >= MIN_EXAMPLES).count() >= 2
}

/// Guess every unreviewed event again against today's galleries (each built
/// once), so labels given since an event was archived count for it: cat
/// events against the cats, person detections against the owner's
/// «Persona» / «Nada» answers. Blocking: it embeds the crops that aren't
/// cached yet. An event that fails is logged and skipped.
pub fn reidentify_pending(archive: &CatArchive, embedder: &Embedder) -> anyhow::Result<Reidentified> {
    let events = archive.list(usize::MAX)?;
    let mut done = Reidentified::default();
    let cats: Vec<&Event> = events.iter().filter(|e| needs_identifying(e)).collect();
    // The two passes don't depend on each other: a failing cat gallery
    // still lets the person detections be checked.
    let cat_gallery = if cats.is_empty() {
        None
    } else {
        gallery(archive, embedder)
            .inspect_err(|error| tracing::warn!(%error, "could not build the cat gallery"))
            .ok()
    };
    if let Some(gallery) = cat_gallery {
        for event in cats {
            match identify_with(archive, embedder, &gallery, &event.id) {
                Ok(guesses) => {
                    done.checked += 1;
                    done.guessed += usize::from(stored_guess(&guesses).is_some());
                    let after = stored(archive, &event.id);
                    let now_sure = after.as_ref().is_some_and(recognised);
                    done.recognised += usize::from(now_sure && !recognised(event));
                    done.changed += usize::from(after.is_some_and(|e| !same_opinion(event, &e)));
                }
                Err(error) => tracing::warn!(%error, id = %event.id, "could not re-identify an event"),
            }
        }
    }
    let people: Vec<&Event> = events.iter().filter(|e| needs_person_check(e)).collect();
    if !people.is_empty() {
        let gallery = person_gallery(archive, embedder)?;
        for event in people {
            match identify_person_with(archive, embedder, &gallery, &event.id) {
                Ok(guess) => {
                    done.checked += 1;
                    done.guessed += usize::from(guess.is_some());
                    let after = stored(archive, &event.id);
                    let now_sure = after.as_ref().is_some_and(surely_nobody);
                    done.nobody += usize::from(now_sure && !surely_nobody(event));
                    done.changed += usize::from(after.is_some_and(|e| !same_opinion(event, &e)));
                }
                Err(error) => tracing::warn!(%error, id = %event.id, "could not re-check a person event"),
            }
        }
    }
    tracing::info!(?done, "pending events re-identified");
    Ok(done)
}

/// Event `id` as stored now, `None` (logged) when it can't be read.
fn stored(archive: &CatArchive, id: &str) -> Option<Event> {
    archive
        .get(id)
        .inspect_err(|error| tracing::warn!(%error, id, "could not read an identified event"))
        .ok()
        .flatten()
}

/// The class the crop of a reviewed person detection stands for: the owner
/// said there was a person, or nothing, or a pet ([`Class::NotACat`]).
fn person_example_classes(event: &Event) -> Vec<(String, Class)> {
    if event.review.is_none() || !event.is_person_detection() || event.crops.len() != 1 {
        return Vec::new();
    }
    let class = match event.kind {
        EventType::Person => Class::Person,
        // «Nada», or a pet the detector took for a person: nobody either way.
        EventType::Movement | EventType::Pet => Class::NotACat,
    };
    vec![(event.crops[0].file.clone(), class)]
}

/// The gallery of reviewed person detections, «Persona» against «Nada».
pub fn person_gallery(archive: &CatArchive, embedder: &Embedder) -> anyhow::Result<Vec<Example>> {
    gallery_of(archive, embedder, person_example_classes)
}

/// Ask whether person detection `id` shows somebody (blocking) and store a
/// sure «nobody» on it. `None` while the gallery can't tell them apart.
pub fn identify_person_with(
    archive: &CatArchive,
    embedder: &Embedder,
    gallery: &[Example],
    id: &str,
) -> anyhow::Result<Option<Guess>> {
    let event = archive
        .get(id)?
        .ok_or_else(|| anyhow::anyhow!("event {id} not found"))?;
    let files: Vec<String> = event.crops.iter().take(1).map(|crop| crop.file.clone()).collect();
    let Some(query) = embeddings(archive, embedder, id, &files)?.into_iter().next() else {
        return Ok(None);
    };
    let guess = classify(&query, gallery, min_margin());
    if let Some(guess) = &guess {
        let nobody = guess.confident && guess.class == Class::NotACat;
        archive.set_person_guess(id, nobody, chrono::Utc::now())?;
    }
    Ok(guess)
}

/// Check the person detections nobody reviewed or checked yet (blocking).
/// Returns how many it is sure show nobody.
pub fn check_new_people(archive: &CatArchive, embedder: &Embedder) -> anyhow::Result<usize> {
    let fresh: Vec<Event> = archive
        .list(usize::MAX)?
        .into_iter()
        .filter(|event| needs_person_check(event) && event.identified_at.is_none())
        .collect();
    if fresh.is_empty() {
        return Ok(0);
    }
    let gallery = person_gallery(archive, embedder)?;
    // Until the owner has answered enough «Persona» and «Nada», there is
    // nothing to compare with: leave the events for a later tick.
    if !can_guess(&gallery) {
        return Ok(0);
    }
    let mut nobody = 0;
    for event in &fresh {
        match identify_person_with(archive, embedder, &gallery, &event.id) {
            Ok(Some(guess)) if guess.confident && guess.class == Class::NotACat => nobody += 1,
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, id = %event.id, "could not check a person event"),
        }
    }
    Ok(nobody)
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
            Class::NotACat | Class::Person => None,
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
            Class::NotACat | Class::Person => None,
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

    fn event(kind: &str, tags: serde_json::Value, reviewed: bool, crops: usize) -> Event {
        event_with_id("cat-1", kind, tags, reviewed, crops)
    }

    fn event_with_id(event_id: &str, kind: &str, tags: serde_json::Value, reviewed: bool, crops: usize) -> Event {
        let mut json = serde_json::json!({
            "id": format!("main-{event_id}"), "event_id": event_id, "camera_id": "main",
            "started_at": "2026-12-01T10:00:00Z", "trigger": "detector", "kind": kind,
            "tags": tags, "frame": "frame.jpg",
            "crops": (0..crops).map(|i| serde_json::json!({
                "file": format!("cat-{i}.jpg"), "confidence": 0.9,
                "bbox": {"x_min": 0.1, "y_min": 0.1, "x_max": 0.5, "y_max": 0.5},
            })).collect::<Vec<_>>(),
        });
        if reviewed {
            json["review"] = serde_json::json!({"by_user": 0, "at": "2026-12-01T11:00:00Z"});
        }
        serde_json::from_value(json).expect("event")
    }

    fn tag(name: &str, source: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"name": name, "source": source, "at": "2026-12-01T10:00:00Z"})
    }

    #[test]
    fn only_unreviewed_events_with_crops_are_identified_again() {
        let none = serde_json::json!([]);
        assert!(needs_identifying(&event("pet", none.clone(), false, 1)));
        assert!(needs_identifying(&event("movement", none.clone(), false, 2)));
        assert!(!needs_identifying(&event("pet", none.clone(), true, 1)));
        assert!(!needs_identifying(&event("person", none.clone(), false, 1)));
        assert!(!needs_identifying(&event("movement", none.clone(), false, 0)));
        // A person detection the person identifier turned into «nothing».
        assert!(!needs_identifying(&event_with_id("person-1", "movement", none, false, 1)));
    }

    #[test]
    fn person_detections_learn_from_persona_and_nada() {
        let none = serde_json::json!([]);
        let person = |kind, reviewed| event_with_id("person-1", kind, serde_json::json!([]), reviewed, 1);
        assert!(needs_person_check(&person("person", false)));
        assert!(needs_person_check(&person("movement", false)));
        assert!(!needs_person_check(&person("person", true)));
        assert!(!needs_person_check(&event("person", none.clone(), false, 1)));

        assert_eq!(person_example_classes(&person("person", true)), vec![("cat-0.jpg".to_string(), Class::Person)]);
        assert_eq!(person_example_classes(&person("movement", true)), vec![("cat-0.jpg".to_string(), Class::NotACat)]);
        assert!(person_example_classes(&person("person", false)).is_empty());
        // A pet the detector took for a person is «nobody» too.
        assert_eq!(person_example_classes(&person("pet", true)), vec![("cat-0.jpg".to_string(), Class::NotACat)]);
        // A cat event reviewed as «Nada» is the cat gallery's business.
        assert!(person_example_classes(&event("movement", none.clone(), true, 1)).is_empty());

        let at = chrono::Utc::now();
        let mut seen = person("person", false);
        seen.apply_person_guess(true, at);
        assert!(surely_nobody(&seen) && seen.identified_at == Some(at));
        seen.apply_person_guess(false, at);
        assert_eq!(seen.kind, EventType::Person);
        assert!(!surely_nobody(&seen));
        // The owner's answer stands, and cat events are left alone.
        let mut reviewed = person("person", true);
        reviewed.apply_person_guess(true, at);
        assert_eq!(reviewed.kind, EventType::Person);
        let mut cat = event("pet", none, false, 1);
        cat.apply_person_guess(true, at);
        assert_eq!(cat.kind, EventType::Pet);
        // The cat identifier never touches a person detection.
        let mut seen = person("person", false);
        seen.apply_guess(&StoredGuess { names: vec!["Luna".into()], confident: true, at });
        assert_eq!(seen.kind, EventType::Person);
        assert!(seen.tags.is_empty() && seen.identified_at.is_none());
    }

    #[test]
    fn recognised_means_every_tag_is_a_sure_guess_on_a_pet() {
        let sure = serde_json::json!({"by": "identifier", "confident": true});
        let unsure = serde_json::json!({"by": "identifier", "confident": false});
        let owner = serde_json::json!({"by": "owner", "user": 0});
        assert!(recognised(&event("pet", serde_json::json!([tag("Luna", sure.clone())]), false, 1)));
        assert!(!recognised(&event("pet", serde_json::json!([tag("Luna", sure.clone()), tag("Nube", unsure.clone())]), false, 2)));
        assert!(!recognised(&event("movement", serde_json::json!([tag("Luna", unsure)]), false, 1)));
        assert!(!recognised(&event("pet", serde_json::json!([tag("Luna", owner)]), true, 1)));
        assert!(!recognised(&event("pet", serde_json::json!([tag("Luna", sure)]), true, 1)));
        assert!(!recognised(&event("pet", serde_json::json!([]), false, 1)));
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

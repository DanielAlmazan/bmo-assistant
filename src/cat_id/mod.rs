//! Which cat is it: the groundwork for telling the household's cats apart.
//!
//! Every camera event is archived as an [`archive::Event`] with a type
//! (movement, person, pet), the trigger that fired it and tags naming who is
//! in it: the plain frame plus a square crop around each detected cat (or
//! around whatever moved). When the Telegram
//! alert for it goes out, the message id is linked to the sighting, so a
//! reply quoting that photo («Aquí sale Luna») labels it
//! ([`feedback::parse_correction`]). Labelled sightings are kept for good and
//! are the training data of the identifier that will name the cat in the
//! alert; unlabelled ones expire after [`archive::UNLABELLED_RETENTION_DAYS`].
//!
//! Who can be in an event (pets and people) is the catalogue of
//! [`subjects`], edited from the web; until one is saved, the pets are the
//! names in `BMO_CAT_NAMES` (comma separated, in `.env`). Names never live
//! in the repository.

// Archiving and cropping are only called by the vision runtime.
#![cfg_attr(not(feature = "hailo-vision"), allow(dead_code))]

pub mod archive;
pub mod crop;
pub mod embedder;
pub mod feedback;
pub mod identify;
pub mod litter;
pub mod subjects;

pub use archive::CatArchive;
pub use feedback::{CatNames, Correction};
pub use subjects::Subjects;

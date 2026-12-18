//! The one rule for a course's own words (design §4.1; D37 as changed on 2026-12-18): may the
//! text of its materials go to a model that runs at this destination?
//!
//! Every feature goes through it, because nothing else puts material text into a prompt: a
//! `Block::Material` holds a `Cleared`, which only `Cleared::text_of` makes, and the prompt
//! built from it knows where that text may go (`RenderedPrompt::may_go_to`, asked before every
//! run). `text_block` is the same rule for code that only asks: a screen, an estimate, a run
//! that is about to send its prompt once more.
//!
//! Titles, dates and week numbers are structure, not text: a course's state decides about them,
//! the student's answer doesn't.

use crate::ai::{BlockReason, Destination, MaterialSharing};
use crate::model::{AiMaterialsState, Course};

/// Why the course's own state keeps AI features from reading it, wherever the model runs:
/// hidden, its AI policy, or its AI switch.
pub fn course_block(course: &Course) -> Option<BlockReason> {
    if course.hidden {
        return Some(BlockReason::CourseHidden);
    }
    match course.ai_materials() {
        AiMaterialsState::Readable => None,
        AiMaterialsState::TurnedOff => Some(BlockReason::CourseAiTurnedOff),
        AiMaterialsState::WithheldByPolicy => Some(BlockReason::CoursePolicyProhibited),
    }
}

/// Why the text of the course's materials may not go to a model at `destination` (`None`: it
/// may): the course's own state first, then the student's answer to question (b). A cloud model
/// gets it only once the answer is "allowed"; "not sure" and no answer yet hold it like "not
/// allowed", each with a reason of its own, so that the app can ask. A model on this computer
/// reads the course whatever the answer.
pub fn text_block(course: &Course, destination: Destination) -> Option<BlockReason> {
    course_block(course).or(match (destination, course.material_sharing) {
        (Destination::OnDevice, _) | (Destination::Cloud, MaterialSharing::Allowed) => None,
        (Destination::Cloud, MaterialSharing::Unanswered) => {
            Some(BlockReason::MaterialSharingUnanswered)
        }
        (Destination::Cloud, MaterialSharing::NotSure) => Some(BlockReason::MaterialSharingNotSure),
        (Destination::Cloud, MaterialSharing::NotAllowed) => {
            Some(BlockReason::MaterialSharingNotAllowed)
        }
    })
}

/// Proof that `text_block` let a course's text go to a destination. Its field is private to
/// this module: there is no other way to one.
#[derive(Clone, Copy, Debug)]
pub(super) struct Cleared {
    destination: Destination,
}

impl Cleared {
    /// `text_block` as a clearance for the text of `course`'s materials.
    pub(super) fn text_of(
        course: &Course,
        destination: Destination,
    ) -> Result<Cleared, BlockReason> {
        match text_block(course, destination) {
            Some(reason) => Err(reason),
            None => Ok(Cleared { destination }),
        }
    }

    #[cfg(test)]
    pub(super) fn for_tests() -> Cleared {
        Cleared {
            destination: Destination::Cloud,
        }
    }

    /// Whether the text may go to `destination`: cleared for the cloud, it may stay here too.
    pub(super) fn covers(self, destination: Destination) -> bool {
        self.destination == Destination::Cloud || destination == Destination::OnDevice
    }
}

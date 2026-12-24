// The codes of a deadline's mark, as the texts name them.

import PageLampKit

public enum DeadlineCodes {
    /// Its name in the texts (`common.doneBy.<name>`).
    public static func name(_ by: DoneBy) -> String {
        switch by {
        case .student: "student"
        case .submitted: "submitted"
        case .excused: "excused"
        case .markedComplete: "marked_complete"
        }
    }

    /// Whether it can be ticked off (the core's rule: no class and no other event).
    public static func canBeDone(_ deadline: Deadline) -> Bool {
        deadlineCanBeDone(kind: deadline.event.kind)
    }
}

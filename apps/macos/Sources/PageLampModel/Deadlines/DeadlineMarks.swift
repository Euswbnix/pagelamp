// Ticking deadlines off (the desktop's `useTick`). The same deadline stands in several lists (This
// Week, its course, the Deadlines page): its tick is kept here once, so all of them show it at once.
// Only that box changes with the click. Once the facade has it, everything is read again in one change:
// the counts, "Next", the menu bar, the reminders (one ticked off gets none).

import Foundation
import Observation
import PageLampKit

/// One deadline's tick, on its way or failed. An object of its own: a click draws its row, not the list.
@Observable @MainActor
public final class DeadlineTick {
    /// Whether it is done, as the student just said: until a read that has it lands.
    public fileprivate(set) var pending: Bool?
    /// What the facade made of it (who says it is done).
    fileprivate(set) var saved: DoneMark?
    /// Its last tick couldn't be saved. Gone with the next one.
    public fileprivate(set) var failed = false
    /// Counts the failures: VoiceOver hears the same one again.
    public fileprivate(set) var failures = 0

    /// The number of the last click: only that one is sent, and only its failure is news.
    @ObservationIgnored fileprivate var clicks = 0
    @ObservationIgnored fileprivate var saving: Task<Void, Never>?
    /// The facade has it: the next read that lands began after that, and has it too.
    @ObservationIgnored fileprivate var isSaved = false

    init() {}

    /// Who says the deadline is done; nil: it is open.
    public func mark(of deadline: Deadline) -> DoneMark? {
        guard let pending else { return deadline.done }
        return pending ? saved ?? DoneMark(by: .student) : nil
    }

    public func isDone(_ deadline: Deadline) -> Bool { mark(of: deadline) != nil }
}

/// The rows ticked in one open list, each as it stood before: it keeps that place until the list is
/// opened again, so nothing moves under the pointer and unticking is the undo. A list holds one of
/// these for as long as it is on screen. Not observed: a click moves nothing.
@MainActor
public final class KeptDeadlines {
    public private(set) var rows: [KeptDeadline] = []

    public init() {}

    /// The list is opened again.
    func clear() { rows = [] }

    func keep(_ deadline: Deadline) {
        guard !rows.contains(where: { $0.eventId == deadline.event.id }) else { return }
        rows.append(KeptDeadline(eventId: deadline.event.id, done: deadline.done != nil))
    }
}

@MainActor
public final class DeadlineMarks {
    private var ticks: [String: DeadlineTick] = [:]
    /// What the facade made of each deadline ticked here, and the how many-th save that was.
    private var stored: [String: (save: Int, done: DoneMark?)] = [:]
    /// How many were saved. A list notes it as it begins to read (`current`).
    private(set) var saves = 0

    init() {}

    /// The tick of a deadline, the same object in every list.
    public func tick(_ deadline: Deadline) -> DeadlineTick {
        let id = deadline.event.id
        if let tick = ticks[id] { return tick }
        let tick = DeadlineTick()
        ticks[id] = tick
        return tick
    }

    /// The student ticks a deadline off, or says that it isn't done after all. `kept`: the list they
    /// did it in.
    public func set(_ deadline: Deadline, done: Bool, in kept: KeptDeadlines?, using model: AppModel) {
        let tick = tick(deadline)
        guard tick.isDone(deadline) != done else { return }
        kept?.keep(deadline)
        tick.clicks += 1
        tick.pending = done
        tick.saved = nil
        tick.isSaved = false
        if tick.failed { tick.failed = false }
        let (click, before) = (tick.clicks, tick.saving)
        let service = model.service
        let id = deadline.event.id
        tick.saving = Task {
            // One after the other: two calls at once could reach the store in either order.
            await before?.value
            guard tick.clicks == click else { return }
            do throws(PageLampFailure) {
                let row = try await service.setDeadlineDone(eventId: id, done: done)
                guard ticks[id] === tick else { return }
                saves += 1
                stored[id] = (saves, row.done)
                guard tick.clicks == click else { return }
                tick.saved = row.done
                tick.isSaved = true
            } catch {
                // It goes back to what is stored, which an earlier click may have changed since the last
                // read: that is read first, so that the row doesn't show the state from before both.
                guard tick.clicks == click else { return }
                await model.refresh()
                guard tick.clicks == click else { return }
                tick.pending = nil
                tick.failed = true
                tick.failures += 1
                return
            }
            // At once, with nothing between: only the refresh begun last lands, so none from before.
            await model.refresh()
        }
    }

    /// Waits until a deadline's last click is saved, or wasn't (tests, snapshots).
    public func settle(_ deadline: Deadline) async { await ticks[deadline.event.id]?.saving?.value }

    /// `rows`, read when `saves` had been saved, with what was saved since. The page's own read can fail or
    /// be overtaken while the lists around it have the tick and let go of it (`landed`).
    func current(_ rows: [Deadline], readAt saves: Int) -> [Deadline] {
        guard self.saves > saves else { return rows }
        return rows.map { row in
            guard let stored = stored[row.event.id], stored.save > saves, stored.done != row.done else { return row }
            return Deadline(event: row.event, courseCode: row.courseCode, courseName: row.courseName, done: stored.done)
        }
    }

    /// The deadlines are shown as just read: a tick that was saved is in them, one on its way isn't.
    func landed() {
        for tick in ticks.values where tick.isSaved {
            tick.isSaved = false
            tick.pending = nil
            tick.saved = nil
        }
    }

    /// Another data source: its deadlines can have the same ids.
    func reset() {
        ticks = [:]
        stored = [:]
    }
}

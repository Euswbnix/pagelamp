// Adding, replacing and removing sources (spec §3.3) and the welcome window's flow (§3.6): the
// mock's checks (the Tauri mock's failure words), the Add Source form, the model's sheet state
// and syncs, the removal texts, and the same calls over the real facade (temp folder, in-memory
// secrets, no network).

import Foundation
import PageLamp
import PageLampKit
import Testing

@testable import PageLampModel

@Suite("Add, replace and remove sources") @MainActor
struct AddSourceTests {
    // MARK: - The mock

    @Test("the mock refuses what the Tauri mock refuses, by kind")
    func mockChecks() async {
        let (_, mock) = makeModel(scenario: .empty)
        func kind(_ call: () async throws -> SourceRecord) async -> PageLampFailure.Kind? {
            do {
                _ = try await call()
                return nil
            } catch {
                return (error as? PageLampFailure)?.kind
            }
        }
        #expect(await kind { try await mock.addFolderSource(path: "  ", termStart: nil, label: nil) } == .invalid)
        #expect(await kind { try await mock.addFolderSource(path: "/Users/demo/missing", termStart: nil, label: nil) } == .notFound)
        #expect(await kind { try await mock.addFolderSource(path: "/Users/demo/Courses", termStart: "next week", label: nil) } == .invalid)
        #expect(await kind { try await mock.addIcalSource(feedUrl: "not a feed", label: nil) } == .invalid)
        #expect(await kind { try await mock.addIcalSource(feedUrl: "https://lms.example.edu/404.ics", label: nil) } == .notFound)
        #expect(await kind { try await mock.addIcalSource(feedUrl: "https://offline.example.edu/feed.ics", label: nil) } == .network)
        #expect(await kind { try await mock.addCanvasSource(baseUrl: "https://offline.example.edu", token: "12345678") } == .network)
        #expect(await kind { try await mock.addCanvasSource(baseUrl: "https://lms.example.edu", token: "short") } == .invalid)
        #expect(await kind { try await mock.addCanvasSource(baseUrl: "https://lms.example.edu", token: "expired-0000") } == .auth)
        #expect(await kind { try await mock.addCanvasSource(baseUrl: "~/canvas", token: "12345678") } == .invalid)

        // Added: ids, names and config as the facade gives them; the same folder again is the
        // source it already is (with the new name); the same Canvas again is refused.
        let folder = try? await mock.addFolderSource(path: "/Users/demo/Courses", termStart: "2026-09-08", label: nil)
        #expect(folder?.id == "folder:mock-1")
        #expect(folder?.label == "Courses")
        #expect(SourceConfig(json: folder?.config ?? "").termStart == "2026-09-08")
        let again = try? await mock.addFolderSource(path: "/Users/demo/Courses", termStart: nil, label: "Fall term")
        #expect(again?.id == "folder:mock-1")
        #expect(again?.label == "Fall term")
        let feed = try? await mock.addIcalSource(feedUrl: "webcal://lms.example.edu/feed.ics", label: "Calendar feed")
        #expect(feed?.id == "ical:mock-2")
        let canvas = try? await mock.addCanvasSource(baseUrl: "LMS.Example.edu.", token: "12345678")
        #expect(canvas?.id == "canvas:lms.example.edu")
        #expect(SourceConfig(json: canvas?.config ?? "").baseURL?.absoluteString == "https://lms.example.edu")
        #expect(await kind { try await mock.addCanvasSource(baseUrl: "https://lms.example.edu", token: "12345678") } == .invalid)
        #expect(await kind { try await mock.updateSourceSecret(sourceId: "folder:mock-1", secret: "x") } == .invalid)
        #expect(await kind { try await mock.updateSourceSecret(sourceId: "canvas:nope", secret: "12345678") } == .notFound)
    }

    // MARK: - The form

    @Test("folder + feed: each part is added on its own, a failed one is tried again alone")
    func folderFeedParts() async {
        let (model, _) = makeModel(scenario: .empty)
        let form = model.makeAddSourceForm()
        #expect(form.kind == .folderFeed)

        // Nothing to add.
        #expect(await form.submitFolderFeed(feedAddress: "   ") == nil)
        #expect(form.missing == [.folderOrFeed])

        // The folder is added, the feed fails: the folder stays added.
        form.setFolder("/Users/demo/Courses")
        form.folderName = "  Fall term "
        form.usesTermStart = true
        #expect(await form.submitFolderFeed(feedAddress: "https://lms.example.edu/404.ics") == nil)
        #expect(form.missing.isEmpty)
        #expect(form.folderAdded?.label == "Fall term")
        #expect(SourceConfig(json: form.folderAdded?.config ?? "").termStart == "2026-09-25")
        #expect(form.failures[.feed]?.kind == .notFound)
        #expect(form.failures[.folder] == nil)
        #expect(AddSourceForm.errorKey(form.failures[.feed]!, part: .feed) == "sources.addErrors.feed.not_found")

        // The next submit adds only the feed, named after its kind in the UI's language.
        let records = await form.submitFolderFeed(feedAddress: "https://lms.example.edu/feed.ics")
        #expect(records?.map(\.id) == ["folder:mock-1", "ical:mock-2"])
        #expect(form.feedAdded?.label == "Calendar feed")
        #expect(form.failures.isEmpty)

        // Only a feed is fine too.
        let feedOnly = model.makeAddSourceForm()
        #expect(await feedOnly.submitFolderFeed(feedAddress: "https://lms.example.edu/other.ics")?.map(\.kind) == [.ical])
    }

    @Test("folder + feed: a rejected feed is asked for again, never left out without a word")
    func rejectedFeedAskedAgain() async {
        let (model, _) = makeModel(scenario: .empty, wrap: { HeldSources(base: $0) })
        let form = model.makeAddSourceForm()
        form.setFolder("/Users/demo/Courses")
        #expect(await form.submitFolderFeed(feedAddress: "https://lms.example.edu/401.ics") == nil)
        #expect(form.folderAdded != nil)
        #expect(form.failures[.feed]?.kind == .auth)

        // The sheet clears a rejected address (rule 3); Add again with the empty field asks for
        // it instead of closing with the folder alone.
        #expect(await form.submitFolderFeed(feedAddress: "") == nil)
        #expect(form.missing == [.feed])
        let records = await form.submitFolderFeed(feedAddress: "https://lms.example.edu/feed.ics")
        #expect(records?.map(\.kind) == [.folder, .ical])
        #expect(form.missing.isEmpty)

        // Any other failure keeps the address in its field; one the student empties leaves the
        // feed out, as on the desktop.
        let other = model.makeAddSourceForm()
        other.setFolder("/Users/demo/Other")
        #expect(await other.submitFolderFeed(feedAddress: "https://offline.example.edu/feed.ics") == nil)
        #expect(other.failures[.feed]?.kind == .network)
        #expect(await other.submitFolderFeed(feedAddress: "")?.map(\.kind) == [.folder])
    }

    @Test("Canvas: missing fields, the address's scheme, the http warning and failures by kind")
    func canvasForm() async {
        let (model, _) = makeModel(scenario: .empty)
        let form = model.makeAddSourceForm()
        form.choose(.canvas)
        #expect(await form.submitCanvas(token: "") == nil)
        #expect(form.missing == [.canvasAddress, .token])

        form.canvasAddress = "http://lms.example.edu"
        #expect(form.isPlainHttp)
        form.canvasAddress = " lms.example.edu "
        #expect(!form.isPlainHttp)
        #expect(AddSourceForm.withScheme("lms.example.edu") == "https://lms.example.edu")
        #expect(AddSourceForm.withScheme("http://lms.example.edu") == "http://lms.example.edu")

        #expect(await form.submitCanvas(token: "expired-0000") == nil)
        #expect(form.missing.isEmpty)
        #expect(form.failures[.canvas]?.kind == .auth)
        #expect(AddSourceForm.errorKey(form.failures[.canvas]!, part: .canvas) == "sources.addErrors.canvas.auth")
        // A kind no field causes gets the common text.
        #expect(AddSourceForm.errorKey(PageLampFailure(kind: .busy, message: ""), part: .canvas) == "common.errors.busy")

        let record = await form.submitCanvas(token: "12345678")
        #expect(record?.id == "canvas:lms.example.edu")
        #expect(form.failures.isEmpty)

        // Switching tiles drops the other kind's missing fields.
        form.choose(.folderFeed)
        #expect(form.missing.isEmpty)
    }

    // MARK: - The model

    @Test("an added source shows at once and syncs on its own; the launch hint is set")
    func addedSourceSyncs() async {
        let settings = InMemorySettingsStore(language: .english)
        let (model, _) = makeModel(scenario: .empty, settings: settings)
        await model.refresh()
        #expect(model.needsWelcome)
        #expect(model.sources.isEmpty)

        let form = model.makeAddSourceForm()
        form.setFolder("/Users/demo/Courses")
        let records = await form.submitFolderFeed(feedAddress: "") ?? []
        await model.sourcesAdded(records)
        #expect(model.sources.map(\.id) == ["folder:mock-1"])
        #expect(model.lastRun?.results.map(\.sourceId) == ["folder:mock-1"])
        #expect(model.lastRun?.results.first?.courses ?? 0 > 0)
        #expect(!model.courses.isEmpty)
        #expect(!model.needsWelcome)
        #expect(settings.hasSourcesOrSkipped)
    }

    @Test("a source added while a sync runs syncs after it")
    func addedDuringSync() async {
        let gate = SyncStepGate()
        let (model, mock) = makeModel(scenario: .demo, gate: gate)
        await model.refresh()
        let running = Task { await model.syncAll() }
        _ = await gate.held()
        #expect(model.isSyncing)

        let record = try? await mock.addIcalSource(feedUrl: "https://lms.example.edu/feed.ics", label: "Calendar feed")
        let added = Task { await model.sourcesAdded([record!]) }
        // It waits for the running sync…
        #expect(await until { model.sources.contains { $0.id == "ical:mock-1" } })
        #expect(model.lastRun == nil)
        await gate.open()
        _ = await running.value
        await added.value
        // …then syncs alone.
        #expect(model.lastRun?.results.map(\.sourceId) == ["ical:mock-1"])
    }

    @Test("Replace: the problem goes, the capsule says so with Sync Now, the secret isn't kept")
    func replaceSecret() async {
        let timers = ManualTimers()
        let (model, _) = makeModel(scenario: .expired, timers: timers)
        await model.refresh()
        let canvas = "canvas:canvas.demo.test"
        // Every fix button presents the sheet over the source.
        model.fixSource(canvas)
        #expect(model.destination == .sources)
        #expect(model.sourceSheet == .replace(model.sources.first { $0.id == canvas }!))

        do {
            try await model.replaceSecret(sourceId: canvas, secret: "revoked-0000")
            Issue.record("expected auth")
        } catch {
            #expect(error.kind == .auth)
        }
        #expect(model.failingSources.map(\.id) == [canvas])

        try? await model.replaceSecret(sourceId: canvas, secret: "new-token-1234")
        #expect(model.failingSources.isEmpty)
        #expect(model.capsule == .replaced(.init(sourceId: canvas, sourceLabel: "Demo Canvas", fix: .replaceToken)))
        await timers.waitForTimer(.seconds(6))
    }

    @Test("Remove: the question counts Canvas downloads; the answer's sheet says where they went")
    func removeCanvas() async {
        let (model, mock) = makeModel(scenario: .demo)
        await model.refresh()
        let canvas = model.sources.first { $0.kind == .canvas }!
        let folder = model.sources.first { $0.kind == .folder }!

        model.showsSourcesPage = true  // the counts are read ahead (`readRemovalCounts`)
        await model.removalCountTask?.value
        model.askToRemove(folder)
        #expect(model.removalQuestion?.preview == nil)
        let folderText = SourceRemovalText.question(source: folder, preview: nil, l10n: model.l10n)
        #expect(folderText == [model.l10n("sources.remove.description.folder")])

        // Nothing downloaded: nothing goes to the Trash, and the question doesn't say it does.
        model.askToRemove(canvas)
        let nothing = try! #require(model.removalQuestion?.preview)
        #expect(nothing.downloadedFiles == 0)
        #expect(SourceRemovalText.question(source: canvas, preview: nothing, l10n: model.l10n).count == 2)

        await mock.simulateDownloadedFiles(course: "\(canvas.id)/course/205")
        await model.refresh()
        await model.removalCountTask?.value
        model.askToRemove(canvas)
        let preview = try! #require(model.removalQuestion?.preview)
        #expect(preview.downloadedFiles == 1)
        #expect(preview.downloadedBytes > 0)
        let text = SourceRemovalText.question(source: canvas, preview: preview, l10n: model.l10n)
        #expect(text.count == 3)
        #expect(text[1] == model.l10n.plural("sources.remove.foldersCounted", count: 1, ["size": model.l10n.bytes(preview.downloadedBytes)]))
        #expect(text.last == model.l10n("sources.remove.kept"))
        // Without the count it says the same, without the number.
        #expect(SourceRemovalText.question(source: canvas, preview: nil, l10n: model.l10n)[1] == model.l10n("sources.remove.folders"))

        // Synced, then its token replaced: the last run's lines and the capsule name the source.
        await model.syncAll()
        try? await model.replaceSecret(sourceId: canvas.id, secret: "demo-token-0000")
        guard case .replaced = model.capsule else {
            Issue.record("expected the replaced capsule")
            return
        }
        #expect(model.lastRun?.results.contains { $0.sourceId == canvas.id } == true)

        let coursesBefore = model.courses.count
        await model.removeSource(canvas)
        #expect(model.capsule == .hidden)
        #expect(model.lastRun?.results.contains { $0.sourceId == canvas.id } != true)
        #expect(model.removalQuestion == nil)
        #expect(!model.sources.contains { $0.id == canvas.id })
        #expect(model.courses.count < coursesBefore)
        guard case .removed(let source, let removal) = model.sourceSheet else {
            Issue.record("expected the result sheet")
            return
        }
        #expect(source.id == canvas.id)
        #expect(removal.folders.count == 1)
        #expect(removal.folders.allSatisfy { $0.outcome == .inTrash })
        #expect(SourceRemovalText.outcome(removal.folders[0], l10n: model.l10n) == model.l10n("sources.remove.outcome.in_trash"))
        #expect(SourceRemovalText.leftBehind(source: source, removal: removal, l10n: model.l10n).isEmpty)

        // A folder source moves nothing: no sheet.
        model.sourceSheet = nil
        await model.removeSource(folder)
        #expect(model.sourceSheet == nil)
    }

    @Test("Remove that failed after moving folders: the source stays, the sheet says where they are")
    func removeHalfFailed() async {
        let (model, mock) = makeModel(scenario: .demo)
        await model.refresh()
        let canvas = model.sources.first { $0.kind == .canvas }!
        await mock.simulateDownloadedFiles(course: "\(canvas.id)/course/205")
        await mock.failNextRemoval()
        await model.removeSource(canvas)
        #expect(model.sources.contains { $0.id == canvas.id }, "the source stays; removing can be tried again")
        guard case .removeFailed(let source, let failure) = model.sourceSheet else {
            Issue.record("expected the failure sheet")
            return
        }
        #expect(source.id == canvas.id)
        #expect(failure.kind == .internal)
        #expect(failure.folders.count == 1)
        // The folders are said once, by the list: the message has no line for them (the FFI
        // passes the core's message alone; pagelamp-ffi tests the same).
        #expect(!failure.message.contains(failure.folders[0].name))
        #expect(failure.folders.allSatisfy { $0.outcome == .inTrash })
        #expect(SourceRemovalText.outcome(failure.folders[0], l10n: model.l10n) == model.l10n("sources.remove.outcome.in_trash"))

        // Tried again: it goes.
        model.sourceSheet = nil
        await model.removeSource(canvas)
        #expect(!model.sources.contains { $0.id == canvas.id })
    }

    @Test("Remove…: asks at once, with the count read when Sources & Sync showed; nothing downloaded, no sentence about the Trash")
    func removalCountReadAhead() async throws {
        let (model, mock) = makeModel(scenario: .demo)
        await model.refresh()
        let canvas = try #require(model.sources.first { $0.kind == .canvas })
        let folder = try #require(model.sources.first { $0.kind == .folder })
        // On another page nothing is read, also after a refresh; Remove… would ask without it.
        await model.removalCountTask?.value
        #expect(await mock.callCount("sourceRemovalPreview") == 0)
        model.askToRemove(canvas)
        #expect(model.removalQuestion == RemovalQuestion(source: canvas, preview: nil))
        model.removalQuestion = nil

        model.showsSourcesPage = true
        await model.removalCountTask?.value
        model.askToRemove(canvas)
        let nothing = try #require(model.removalQuestion?.preview)
        #expect(nothing.downloadedFiles == 0)
        let text = SourceRemovalText.question(source: canvas, preview: nothing, l10n: model.l10n)
        #expect(text == [model.l10n("sources.remove.description.canvas"), model.l10n("sources.remove.kept")])
        // A folder source has no count; it wasn't asked for one.
        model.askToRemove(folder)
        #expect(model.removalQuestion == RemovalQuestion(source: folder, preview: nil))
        #expect(await mock.callCount("sourceRemovalPreview") == 1)

        // Left again: a refresh reads nothing.
        model.showsSourcesPage = false
        await model.refresh()
        await model.removalCountTask?.value
        #expect(await mock.callCount("sourceRemovalPreview") == 1)
    }

    @Test("Remove…: a file downloaded by a sync is in the count after it")
    func removalCountAfterSync() async throws {
        let (model, mock) = makeModel(scenario: .demo)
        await model.refresh()
        model.showsSourcesPage = true
        await model.removalCountTask?.value
        let canvas = try #require(model.sources.first { $0.kind == .canvas })
        await mock.simulateDownloadedFiles(course: "\(canvas.id)/course/205")
        await model.syncSource(canvas.id)
        await model.removalCountTask?.value
        model.askToRemove(canvas)
        let count = try #require(model.removalQuestion?.preview)
        #expect(count.downloadedFiles == 1)
        let text = SourceRemovalText.question(source: canvas, preview: count, l10n: model.l10n)
        #expect(text.contains(model.l10n.plural("sources.remove.foldersCounted", count: 1, ["size": model.l10n.bytes(count.downloadedBytes)])))
    }

    @Test("Remove…: a count not there yet leaves the safe wording, and coming late it changes nothing on screen; a new list drops the old count")
    func removalCountNotThere() async throws {
        let hold = CallHold()
        let (model, _) = makeModel(scenario: .demo, wrap: { HeldSources(base: $0, previewHold: hold) })
        await model.refresh()
        let canvas = try #require(model.sources.first { $0.kind == .canvas })
        await hold.arm()
        model.showsSourcesPage = true
        await hold.waitUntilHeld()
        model.askToRemove(canvas)
        let question = try #require(model.removalQuestion)
        #expect(question.preview == nil)
        // Without the count: the folders go to the Trash, as when the core can't tell.
        #expect(SourceRemovalText.question(source: canvas, preview: nil, l10n: model.l10n) == [
            model.l10n("sources.remove.description.canvas"),
            model.l10n("sources.remove.folders"),
            model.l10n("sources.remove.kept"),
        ])
        await hold.release()
        await model.removalCountTask?.value
        #expect(model.removalQuestion == question)
        model.removalQuestion = nil
        model.askToRemove(canvas)
        #expect(model.removalQuestion?.preview != nil)
        model.removalQuestion = nil

        // A refresh: the old list's count is gone at once, the new one's comes.
        await hold.arm()
        await model.refresh()
        await hold.waitUntilHeld()
        model.askToRemove(canvas)
        #expect(model.removalQuestion?.preview == nil)
        model.removalQuestion = nil
        await hold.release()
        await model.removalCountTask?.value
        model.askToRemove(canvas)
        #expect(model.removalQuestion?.preview != nil)
    }

    @Test("Remove…: a count that can't be read isn't tried again before the next refresh; another data source brings none of the old ones")
    func removalCountFails() async throws {
        let hold = CallHold()
        let (model, mock) = makeModel(scenario: .demo, wrap: { HeldSources(base: $0, previewHold: hold) })
        await model.refresh()
        let canvas = try #require(model.sources.first { $0.kind == .canvas })
        await hold.arm(failing: PageLampFailure(kind: .internal, message: "database locked"))
        model.showsSourcesPage = true
        await hold.waitUntilHeld()
        await hold.release()
        await model.removalCountTask?.value
        for _ in 0 ..< 20 { await Task.yield() }
        #expect(await mock.callCount("sourceRemovalPreview") == 1)
        model.askToRemove(canvas)
        #expect(model.removalQuestion?.preview == nil)
        model.removalQuestion = nil
        await model.refresh()
        await model.removalCountTask?.value
        #expect(await mock.callCount("sourceRemovalPreview") == 2)
        #expect(model.removalCounts[canvas.id] != nil)

        // A read still on its way when the data source changes lands nowhere.
        await hold.arm()
        await model.refresh()
        await hold.waitUntilHeld()
        let old = model.removalCountTask
        await model.useMock(.empty)
        await hold.release()
        await old?.value
        #expect(model.removalCounts.isEmpty)
    }

    @Test("A removal in progress: nothing else removes or replaces, a shown result stays, a failure reads the list again")
    func removalInProgress() async {
        let hold = CallHold()
        let (model, mock) = makeModel(scenario: .demo, wrap: { HeldSources(base: $0, removeHold: hold) })
        await model.refresh()
        let canvas = model.sources.first { $0.kind == .canvas }!
        let folder = model.sources.first { $0.kind == .folder }!
        await mock.simulateDownloadedFiles(course: "\(canvas.id)/course/205")

        await hold.arm()
        let removing = Task { await model.removeSource(canvas) }
        await hold.waitUntilHeld()
        #expect(model.removingSourceId == canvas.id)
        #expect(!model.canShowAddSource)
        // A second removal and a question wait; so do Add Source… and the fix buttons.
        await model.removeSource(folder)
        model.askToRemove(folder)
        #expect(model.removalQuestion == nil)
        #expect(model.sources.contains { $0.id == folder.id })
        model.showAddSource()
        #expect(model.sourceSheet == nil)
        model.fixSource(canvas.id)
        #expect(model.sourceSheet == nil)
        await hold.release()
        await removing.value
        #expect(model.removingSourceId == nil)
        guard case .removed(let removed, _) = model.sourceSheet else {
            Issue.record("expected the result sheet, got \(String(describing: model.sourceSheet))")
            return
        }
        #expect(removed.id == canvas.id)

        // Another result doesn't replace the one shown (its folder list stays until Done).
        await mock.failNextRemoval()
        await model.removeSource(folder)
        guard case .removed(let shown, _) = model.sourceSheet else {
            Issue.record("the shown result was replaced")
            return
        }
        #expect(shown.id == canvas.id)
        // Nor can Add Source… replace it.
        model.showAddSource()
        #expect(model.sourceSheet?.id == "removed:\(shown.id)")

        // A failed removal reads the list again: a source gone meanwhile goes from the page too.
        model.sourceSheet = nil
        let other = model.sources.first { $0.id != folder.id }
        if let other { _ = try? await mock.removeSource(sourceId: other.id) }
        await mock.failNextRemoval()
        await model.removeSource(folder)
        guard case .removeFailed = model.sourceSheet else {
            Issue.record("expected the failure sheet")
            return
        }
        if let other { #expect(!model.sources.contains { $0.id == other.id }) }
    }

    @Test("A facade error brings the folders a failed removal moved, whatever its case")
    func failureFromFacade() {
        let folder = SourceFolder(name: "DEMO205-205", outcome: .inTrash, path: nil)
        let message = "database or disk is full\nDEMO205-205: in the Trash"
        let errors: [PageLampError] = [
            .Internal(message: message, folders: [folder]),
            .NotFound(message: message, folders: [folder]),
            .Blocked(message: message, reason: nil, folders: [folder]),
            .Model(message: message, kind: nil, retryAfterSecs: nil, folders: [folder]),
        ]
        for error in errors {
            #expect(PageLampFailure(error).folders == [folder])
        }
        #expect(PageLampFailure(PageLampError.Busy(message: "b", folders: [])).folders.isEmpty)
    }

    @Test("Remove while a sync runs fails with busy, shown in the sheet")
    func removeWhileSyncing() async {
        let gate = SyncStepGate()
        let (model, _) = makeModel(scenario: .demo, gate: gate)
        await model.refresh()
        let source = model.sources[0]
        let running = Task { await model.syncAll() }
        _ = await gate.held()
        await model.removeSource(source)
        #expect(model.sourceSheet == .removeFailed(source, PageLampFailure(kind: .busy, message: "A sync is running. Try again when it has finished.")))
        #expect(model.sources.contains { $0.id == source.id })
        await gate.open()
        _ = await running.value
    }

    @Test("what removing left behind: the secret's keychain entry and the backup")
    func leftBehind() {
        let l10n = L10n(locale: Locale(identifier: "en"), table: .app)
        let canvas = SourceRecord(id: "canvas:x", kind: .canvas, label: "Canvas", config: "{}", lastSyncedAt: nil, lastError: nil, lastErrorKind: nil)
        let notes = SourceRemovalText.leftBehind(
            source: canvas, removal: SourceRemoval(folders: [], secretLeft: true, backupLeft: true), l10n: l10n
        )
        #expect(notes.count == 2)
        #expect(notes[0].contains("dev.pagelamp") && notes[0].contains("canvas:x"))
        #expect(notes[1] == l10n("removal.toast.backupFailed"))
        let kept = SourceFolder(name: "DEMO101-1", outcome: .kept, path: "/tmp/demo")
        #expect(SourceRemovalText.outcome(kept, l10n: l10n).contains("/tmp/demo"))
    }

    @Test("the disclosure's acknowledgement is kept in the app's settings")
    func disclosure() async {
        let settings = InMemorySettingsStore(language: .english)
        let (model, _) = makeModel(scenario: .empty, settings: settings)
        #expect(model.disclosureAcknowledgedAt == nil)
        model.setDisclosureAcknowledged(true)
        #expect(model.disclosureAcknowledgedAt == TestClock.now)
        #expect(settings.disclosureAcknowledgedAt == TestClock.now)
        // A new model (the next launch) reads it.
        let (next, _) = makeModel(scenario: .empty, settings: settings)
        #expect(next.disclosureAcknowledgedAt == TestClock.now)
    }

    // MARK: - The welcome window

    @Test("welcome: I understand, a source, the first sync and what it found")
    func welcomeFlow() async {
        let settings = InMemorySettingsStore(language: .english)
        let (model, _) = makeModel(scenario: .empty, settings: settings)
        await model.start()
        let welcome = WelcomeModel(model: model)
        #expect(welcome.step == .welcome)
        #expect(!welcome.acknowledged)

        // Get Started needs "I understand".
        welcome.start(understood: false)
        #expect(welcome.step == .welcome)
        welcome.start(understood: true)
        #expect(welcome.step == .source)
        #expect(settings.disclosureAcknowledgedAt != nil)
        welcome.back()
        #expect(welcome.step == .welcome)
        welcome.start(understood: false)  // confirmed before: no tick needed again
        #expect(welcome.step == .source)

        // A failed add stays on the step.
        welcome.form.choose(.canvas)
        welcome.form.canvasAddress = "lms.example.edu"
        await welcome.addAndContinue(feedAddress: "", token: "bad-token-00")
        #expect(welcome.step == .source)
        #expect(welcome.form.failures[.canvas]?.kind == .auth)

        await welcome.addAndContinue(feedAddress: "", token: "good-token-00")
        #expect(welcome.step == .sync)
        #expect(welcome.syncState == .done)
        #expect(welcome.courses > 0 && welcome.materials > 0)
        #expect(welcome.canvasSynced)
        #expect(settings.hasSourcesOrSkipped)
    }

    @Test("welcome: a sync that can't run says so; Try Again runs it")
    func welcomeBusy() async {
        let (model, mock) = makeModel(scenario: .empty)
        await model.start()
        let welcome = WelcomeModel(model: model)
        welcome.start(understood: true)
        await mock.setExternalSyncRunning(true)
        await welcome.addAndContinue(feedAddress: "https://lms.example.edu/feed.ics", token: "")
        #expect(welcome.step == .sync)
        guard case .failed(let failure?) = welcome.syncState else {
            Issue.record("expected a failure, got \(welcome.syncState)")
            return
        }
        #expect(failure.kind == .busy)
        await mock.setExternalSyncRunning(false)
        await welcome.runFirstSync()
        #expect(welcome.syncState == .done)
        #expect(welcome.courses == 0)
    }

    @Test("welcome: a part added before Skip reaches the shell; Add and Continue runs once at a time")
    func welcomeHandsOverParts() async {
        let (model, _) = makeModel(scenario: .empty)
        await model.start()
        let welcome = WelcomeModel(model: model)
        welcome.start(understood: true)
        welcome.form.setFolder("/Users/demo/Courses")

        // Pressed twice (Return and the button): the second does nothing, and Back waits.
        let first = Task { await welcome.addAndContinue(feedAddress: "https://lms.example.edu/404.ics", token: "") }
        await Task.yield()
        #expect(welcome.adding)
        await welcome.addAndContinue(feedAddress: "https://lms.example.edu/404.ics", token: "")
        welcome.back()
        #expect(welcome.step == .source)
        await first.value
        #expect(!welcome.adding)
        #expect(welcome.step == .source)
        #expect(welcome.form.folderAdded != nil)
        #expect(model.sources.isEmpty, "not handed over until the step ends")

        // Back, then Skip for Now (or the window closed): the folder reaches the shell, unsynced.
        welcome.back()
        welcome.skip()
        #expect(await until { model.sources.map(\.kind) == [.folder] })
        #expect(model.lastRun == nil)
        // Once only.
        welcome.skip()
        #expect(model.sources.count == 1)

        // A fresh flow (Window ▸ Set Up PageLamp…) starts at step 1.
        model.requestWelcome()
        let again = WelcomeModel(model: model)
        #expect(again.step == .welcome)
        #expect(again.form.folderAdded == nil)
    }

    @Test("Skip for Now keeps the main window from now on")
    func skip() {
        let settings = InMemorySettingsStore(language: .english)
        let (model, _) = makeModel(scenario: .empty, settings: settings)
        #expect(model.needsWelcome)
        WelcomeModel(model: model).skip()
        #expect(!model.needsWelcome)
        #expect(settings.hasSourcesOrSkipped)
        #expect(!model.welcomeAsked)
        model.requestWelcome()
        #expect(model.welcomeAsked)
    }

    // MARK: - The real facade

    @Test("add, replace and remove over the real facade (temp folder, in-memory secrets)")
    func realFacade() async throws {
        let dir = URL(filePath: NSTemporaryDirectory(), directoryHint: .isDirectory)
            .appending(path: "PageLampModelTests-\(UUID().uuidString)", directoryHint: .isDirectory)
        let courses = dir.appending(path: "Courses", directoryHint: .isDirectory)
        try FileManager.default.createDirectory(at: courses, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let core = try await PageLamp.openWithMemorySecrets(dataDir: dir.appending(path: "data").path(percentEncoded: false))
        let service: any PageLampService = LiveService(core: core)

        let path = courses.path(percentEncoded: false)
        let folder = try await service.addFolderSource(path: path, termStart: "2026-09-08", label: "Fall term")
        #expect(folder.kind == .folder)
        #expect(folder.label == "Fall term")
        #expect(SourceConfig(json: folder.config).termStart == "2026-09-08")
        #expect(try await service.status().sources.map(\.id) == [folder.id])

        func failure(_ call: () async throws -> Void) async -> PageLampFailure.Kind? {
            do {
                try await call()
                return nil
            } catch {
                return (error as? PageLampFailure)?.kind
            }
        }
        // Checked before anything is fetched: no network.
        #expect(await failure { _ = try await service.addFolderSource(path: dir.appending(path: "nope").path(percentEncoded: false), termStart: nil, label: nil) } == .invalid)
        #expect(await failure { _ = try await service.addIcalSource(feedUrl: "not a feed address", label: nil) } == .invalid)
        #expect(await failure { _ = try await service.updateSourceSecret(sourceId: folder.id, secret: "x") } != nil)
        #expect(await failure { _ = try await service.removeSource(sourceId: "folder:nope") } == .notFound)

        // A folder source: nothing downloaded, nothing moved, no secret.
        let preview = try await service.sourceRemovalPreview(sourceId: folder.id)
        #expect(preview.downloadedFiles == 0 && preview.uncountedFolders.isEmpty)
        let removal = try await service.removeSource(sourceId: folder.id)
        #expect(removal.folders.isEmpty && !removal.secretLeft)
        #expect(try await service.status().sources.isEmpty)
        // The student's folder is never touched.
        #expect(FileManager.default.fileExists(atPath: path))
    }
}

/// The mock, with a rejected feed address ("401" in it: the core's `auth`, which the Tauri mock
/// doesn't make), and the removal preview and removal going through a `CallHold` each (if given).
private struct HeldSources: ForwardingService {
    let base: any PageLampService
    var previewHold: CallHold?
    var removeHold: CallHold?

    func addIcalSource(feedUrl: String, label: String?) async throws(PageLampFailure) -> SourceRecord {
        if feedUrl.contains("401") {
            throw PageLampFailure(kind: .auth, message: "The calendar feed address returned 401 Unauthorized.")
        }
        return try await base.addIcalSource(feedUrl: feedUrl, label: label)
    }

    func sourceRemovalPreview(sourceId: String) async throws(PageLampFailure) -> SourceRemovalPreview {
        let preview = try await base.sourceRemovalPreview(sourceId: sourceId)
        if let failure = await previewHold?.pass() { throw failure }
        return preview
    }

    func removeSource(sourceId: String) async throws(PageLampFailure) -> SourceRemoval {
        if let failure = await removeHold?.pass() { throw failure }
        return try await base.removeSource(sourceId: sourceId)
    }
}

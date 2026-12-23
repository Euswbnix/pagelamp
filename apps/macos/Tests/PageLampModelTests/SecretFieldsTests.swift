// What the student types in the secure fields (a calendar feed's address, a Canvas token, a
// replacement for either) is what the facade gets: the add and replace calls, trimmed where the
// form trims, and nothing else.

import Foundation
import PageLampKit
import PageLampModel
import Testing

@Suite("Secret fields reach the facade") @MainActor
struct SecretFieldsTests {
    @Test("the feed address and the Canvas token typed reach the add calls, trimmed")
    func addCalls() async throws {
        let calls = SecretCalls()
        let (model, _) = makeModel(scenario: .empty, wrap: { RecordingSecrets(base: $0, calls: calls) })
        await model.refresh()

        let folderFeed = model.makeAddSourceForm()
        folderFeed.choose(.folderFeed)
        folderFeed.folderPath = "/Users/demo/Documents/Winter"
        let added = try #require(await folderFeed.submitFolderFeed(feedAddress: "  https://calendar.example.edu/feed/demo-0000.ics \n"))
        #expect(added.count == 2)
        #expect(await calls.feeds == ["https://calendar.example.edu/feed/demo-0000.ics"])

        let canvas = model.makeAddSourceForm()
        canvas.choose(.canvas)
        canvas.canvasAddress = "lms.example.edu"
        #expect(await canvas.submitCanvas(token: " demo-token-0000\t") != nil)
        #expect(await calls.canvas == [CanvasCall(baseUrl: "https://lms.example.edu", token: "demo-token-0000")])

        // An empty field calls nothing.
        #expect(await canvas.submitCanvas(token: "   ") == nil)
        #expect(await calls.canvas.count == 1)
    }

    @Test("a replacement secret reaches the replace call as given")
    func replaceCall() async throws {
        let calls = SecretCalls()
        let (model, _) = makeModel(scenario: .demo, wrap: { RecordingSecrets(base: $0, calls: calls) })
        await model.refresh()
        let canvas = try #require(model.sources.first { $0.kind == .canvas })
        try await model.replaceSecret(sourceId: canvas.id, secret: "demo-token-0001")
        #expect(await calls.replaced == [Replaced(sourceId: canvas.id, secret: "demo-token-0001")])
    }
}

private struct CanvasCall: Equatable, Sendable {
    let baseUrl: String
    let token: String
}

private struct Replaced: Equatable, Sendable {
    let sourceId: String
    let secret: String
}

/// The secrets the facade was called with, in order.
private actor SecretCalls {
    var feeds: [String] = []
    var canvas: [CanvasCall] = []
    var replaced: [Replaced] = []

    func noteFeed(_ address: String) { feeds.append(address) }
    func noteCanvas(_ call: CanvasCall) { canvas.append(call) }
    func noteReplaced(_ call: Replaced) { replaced.append(call) }
}

/// The mock, noting what each secret-taking call was given.
private struct RecordingSecrets: ForwardingService {
    let base: any PageLampService
    let calls: SecretCalls

    func addIcalSource(feedUrl: String, label: String?) async throws(PageLampFailure) -> SourceRecord {
        await calls.noteFeed(feedUrl)
        return try await base.addIcalSource(feedUrl: feedUrl, label: label)
    }

    func addCanvasSource(baseUrl: String, token: String) async throws(PageLampFailure) -> SourceRecord {
        await calls.noteCanvas(CanvasCall(baseUrl: baseUrl, token: token))
        return try await base.addCanvasSource(baseUrl: baseUrl, token: token)
    }

    func updateSourceSecret(sourceId: String, secret: String) async throws(PageLampFailure) -> SourceRecord {
        await calls.noteReplaced(Replaced(sourceId: sourceId, secret: secret))
        return try await base.updateSourceSecret(sourceId: sourceId, secret: secret)
    }
}

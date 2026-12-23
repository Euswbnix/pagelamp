// The performance probe drives the app as a student would (it replaces a token, saves dates,
// syncs): it runs on mock data only, whatever PAGELAMP_PERF_PROBE asks for.

import PageLamp
import PageLampModel
import Testing

@Suite("The perf probe runs on mock data only")
struct PerfProbeGateTests {
    @Test("on mock data the modes asked for run; on the student's data nothing runs")
    func mockOnly() {
        let main = PerfProbeGate.mainModes
        #expect(PerfProbeGate.decide("status,dates", dataMode: .mock(.preview), known: main) == .run(["status", "dates"]))
        #expect(PerfProbeGate.decide("status,dates", dataMode: .live, known: main) == .refused)
        #expect(PerfProbeGate.decide("noop", dataMode: .live, known: main) == .refused)
        #expect(PerfProbeGate.decide("welcome", dataMode: .mock(.preview), known: PerfProbeGate.welcomeModes) == .run(["welcome"]))
        #expect(PerfProbeGate.decide("welcome", dataMode: .live, known: PerfProbeGate.welcomeModes) == .refused)
        #expect(PerfProbeGate.allows(.mock(.empty)))
        #expect(!PerfProbeGate.allows(.live))
    }

    @Test("no value, an empty one or a mode it doesn't know asks for nothing")
    func notRequested() {
        let main = PerfProbeGate.mainModes
        for dataMode: DataMode in [.mock(.preview), .live] {
            #expect(PerfProbeGate.decide(nil, dataMode: dataMode, known: main) == .notRequested)
            #expect(PerfProbeGate.decide("", dataMode: dataMode, known: main) == .notRequested)
            #expect(PerfProbeGate.decide("status,nope", dataMode: dataMode, known: main) == .notRequested)
            // The welcome mode is the welcome window's, not the main window's (and back).
            #expect(PerfProbeGate.decide("welcome", dataMode: dataMode, known: main) == .notRequested)
            #expect(PerfProbeGate.decide("status", dataMode: dataMode, known: PerfProbeGate.welcomeModes) == .notRequested)
        }
    }
}

// Decoding of the download-failure fields added in 0.6.1: a new host sends a
// plain-language `reason` and, while retrying a transient error, a `retry`
// object; an older host sends neither, and the app must still decode cleanly and
// fall back to a generic message.

import XCTest
@testable import Reelden

final class FailureReasonTests: XCTestCase {
    private func decodeJobs(_ json: String) throws -> [Job] {
        try JSONDecoder().decode(JobList.self, from: Data(json.utf8)).jobs
    }

    func testNewHostFailureCarriesReason() throws {
        let json = """
        {"jobs":[{"id":"a","title":"t","host":"h","status":"failed","error":"temporary",
          "reason":"網站暫時拒絕連線，請稍後重試。","files":[],"folder":"f"}],
         "folders":[],"categories":[],"unfiled":"f","disk":true}
        """
        let job = try XCTUnwrap(decodeJobs(json).first)
        XCTAssertEqual(job.error, "temporary", "the raw code is kept for logic")
        XCTAssertEqual(job.reason, "網站暫時拒絕連線，請稍後重試。")
        XCTAssertFalse(job.isRetrying, "a settled failure is not retrying")
    }

    func testRetryingJobDecodesProgressBadge() throws {
        let json = """
        {"jobs":[{"id":"a","title":"t","host":"h","status":"running","error":null,
          "retry":{"done":1,"total":3},"files":[],"folder":"f"}],
         "folders":[],"categories":[],"unfiled":"f","disk":true}
        """
        let job = try XCTUnwrap(decodeJobs(json).first)
        XCTAssertTrue(job.isRetrying)
        XCTAssertEqual(job.retry?.done, 1)
        XCTAssertEqual(job.retry?.total, 3)
    }

    // Backward compatibility: an older host omits reason and retry entirely.
    func testOlderHostFailureDecodesWithoutReasonOrRetry() throws {
        let json = """
        {"jobs":[{"id":"a","title":"t","host":"h","status":"failed","error":"download_failed",
          "files":[],"folder":"f"}],
         "folders":[],"categories":[],"unfiled":"f","disk":true}
        """
        let job = try XCTUnwrap(decodeJobs(json).first)
        XCTAssertNil(job.reason, "no reason from an older host")
        XCTAssertNil(job.retry)
        XCTAssertFalse(job.isRetrying)
    }

    func testDiagnosticsDecodes() throws {
        let json = #"{"log":"嘗試 1/4\n  → removed","reason":"影片是私人或已移除。"}"#
        let diagnostics = try JSONDecoder().decode(Diagnostics.self, from: Data(json.utf8))
        XCTAssertTrue(diagnostics.log.contains("嘗試 1/4"))
        XCTAssertEqual(diagnostics.reason, "影片是私人或已移除。")
    }
}

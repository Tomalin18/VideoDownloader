// Deterministic stress fixtures for the layout harness (PR #61 QA P3.2). Long
// unbroken titles/URLs/folder names and a filled queue + library are what
// actually catch horizontal overflow and wrapping regressions; an empty page
// rarely does. The error/loading states are driven per-test via page.route in
// layout.spec.mjs — the server just serves this populated payload.

const LONG_URL = `https://example.com/watch?v=${"x".repeat(90)}&list=${"y".repeat(40)}`;
const LONG_TITLE = `超長影片標題不含空白${"長".repeat(40)}結尾`;
const LONG_FOLDER = `非常長的資料夾名稱用於測試水平溢出${"料".repeat(24)}`;
const LONG_REASON = `伺服器回應 500 ${"錯誤訊息".repeat(20)}`;

// Matches crates/engine/src/http.rs /api/jobs: { jobs, folders, disk, space, categories }.
export const jobsPayload = {
  disk: true,
  space: { free: 523_000_000_000, low: false, full: false },
  categories: {},
  folders: ["動畫", LONG_FOLDER],
  jobs: [
    {
      id: "run1",
      title: LONG_URL,
      host: "a-very-long-device-hostname-used-for-overflow-testing.local",
      kind: "video",
      status: "running",
      progress: { percent: 37, estimated: true },
      playable: [],
      files: [],
    },
    {
      id: "done1",
      title: LONG_TITLE,
      folder: "動畫",
      kind: "video",
      status: "done",
      playable: [true],
      files: ["episode-01.mp4"],
      watched: { 0: { seconds: 90, duration: 1200, updated_at: 3 } },
    },
    { id: "done2", title: "一般標題一", folder: "動畫", kind: "video", status: "done", playable: [true], files: ["a.mp4"] },
    { id: "done3", title: "一般標題二", folder: LONG_FOLDER, kind: "audio", status: "done", playable: [true], files: ["b.m4a"] },
    {
      id: "err1",
      title: `下載失敗的長項目 ${LONG_URL}`,
      kind: "video",
      status: "error",
      error: "download_failed",
      reason: LONG_REASON,
      playable: [],
      files: [],
    },
  ],
};

// Non-t template vars for crates/engine/web/templates/watch.html.
export const watchVars = {
  title: LONG_TITLE,
  folder: "動畫",
  back_url: "/",
  stream_url: "/stream/done1/0",
  file_url: "/files/done1/0",
  job_id: "done1",
  position: "0",
  resume: "0.0",
  variants: "",
  original: "0",
  kind: "video",
  next_link: "",
};

# 分支與工作隔離

1. 查看 git status -sb、git branch -vv、git worktree list、git diff --stat、git diff --cached 與未追蹤檔。核對遠端與本機 SHA，無新資料就標記查核時間。不要以分支名稱推斷最新狀態。
2. main 代表正式線，dev 用於整合。一般從核對過的 dev 建 feat/名稱 或 fix/名稱，不用 feature/ 或 hotfix/。正式緊急修正從 main 開 fix/，發布後回補 dev；必要才開 release/。main、dev 都不直接開發。
3. git rev-list --left-right --count origin/dev...origin/main 確認差異。若 dev 缺正式修正，不在過期基線重做或覆寫，先保存目前成果並列出同步缺口。未合併分支可能已 squash，查 PR 和實際差異後再判斷。
4. 小型相關工作可沿用原分支。獨立任務用 git worktree add -b feat/name ../reelden-name origin/dev。切換前將目的、分支、已驗證、剩餘、阻塞及恢復位置寫入 [STATUS](../STATUS.md)。必要時僅暫存自有路徑做 WIP commit。不要清理別人的 worktree、批次 stash、強推、reset --hard 或 clean。
5. Conventional Commits，例如 feat(ios): 支援匯入錄音。按路徑或 hunk 暫存，核對 git diff --cached --check 與實際差異，確認新增檔可從乾淨 checkout 還原。勿提交憑證、正式資料、測試錄音或建置產物。依 [AGENTS](../AGENTS.md) 驗證與更新文件，PR 記錄基線、範圍、驗證及未完成項。

## 推送與 CI

- 推送前跑 `python3 tools/check-project.py`、`git diff --check` 和受影響的既有測試。調整 Actions 時用 `actionlint` 檢查變更的工作流程，核對分支、PR 和標籤各自會觸發的工作。
- 一般 CI 的 Mac 檢查共用一台執行機。分支和 PR 依路徑試打包，版本標籤只觸發正式打包。新增 Mac 檢查優先放進既有工作，避免同一份程式重複排隊。
- 推送後按 SHA 查首次執行的工作與註解。若所有未通過工作都註明 `not acquired by Runner`，用 `gh run rerun <run-id> --failed` 只重排失敗工作，不推空提交。遇到實際步驟失敗先查日誌並重現，使用者取消或被新提交取代的工作不重跑。

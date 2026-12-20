#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
用法：download-video.sh [-o 儲存資料夾] '影片網址' ['另一個影片網址' ...]

支援 yt-dlp 能辨識的影片頁面，以及 MP4、WebM、HLS 等媒體網址。
yt-dlp 找不到影片來源時，改用 Playwright 偵測播放器載入的媒體網址。
預設存到 /Volumes/TomaSSD/Videos，依來源選擇畫質並合併分開的影音軌。
請下載你有權保存的影片。DRM 保護的影片不在支援範圍內。

  -o 資料夾   指定儲存位置
  -h         顯示用法

首次使用（macOS）：brew install yt-dlp ffmpeg
啟用 Playwright 備援：
  python3 -m venv ~/.venvs/download-video
  ~/.venvs/download-video/bin/python -m pip install playwright
  ~/.venvs/download-video/bin/python -m playwright install chromium
EOF
}

output_dir="/Volumes/TomaSSD/Videos"
while getopts ':ho:' option; do
  case "$option" in
    h) usage; exit 0 ;;
    o) output_dir="$OPTARG" ;;
    :) printf '選項 -%s 需要一個資料夾路徑。\n' "$OPTARG" >&2; exit 2 ;;
    \?) printf '未知的選項：-%s\n' "$OPTARG" >&2; exit 2 ;;
  esac
done
shift "$((OPTIND - 1))"

if [[ $# -eq 0 || -z "$output_dir" ]]; then
  usage >&2
  exit 2
fi

for url in "$@"; do
  if [[ ! "$url" =~ ^https?://[^/?#[:space:]]+[^[:space:]]*$ ]]; then
    printf '請提供有效的 HTTP 或 HTTPS 網址，並以引號包住。\n' >&2
    exit 2
  fi
done

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
venv_bin="$HOME/.venvs/download-video/bin"
downloader=yt-dlp
browser_python=python3
if [[ -x "$venv_bin/yt-dlp" ]]; then
  downloader="$venv_bin/yt-dlp"
fi
if [[ -x "$venv_bin/python" ]]; then
  browser_python="$venv_bin/python"
fi

for dependency in "$downloader" ffmpeg ffprobe; do
  if ! command -v "$dependency" >/dev/null 2>&1; then
    printf '缺少 %s，請執行 brew install yt-dlp ffmpeg。\n' "$dependency" >&2
    exit 127
  fi
done

# Resolve relative paths before passing them to yt-dlp.
if [[ "$output_dir" != /* ]]; then
  output_dir="$PWD/$output_dir"
fi
if [[ "$output_dir" == /Volumes/TomaSSD || "$output_dir" == /Volumes/TomaSSD/* ]]; then
  mount_point="$(diskutil info -plist /Volumes/TomaSSD | plutil -extract MountPoint raw - 2>/dev/null)" || mount_point=""
  if [[ "$mount_point" != /Volumes/TomaSSD || ! -w "$mount_point" ]]; then
    printf '請先掛載可寫入的 TomaSSD。\n' >&2
    exit 1
  fi
fi
mkdir -p -- "$output_dir"

download_options=(
  --ignore-config --no-playlist --no-overwrites --abort-on-unavailable-fragments
  --paths "$output_dir"
  --output '%(title).45s [%(extractor_key).30s-%(id).32s].%(ext)s'
  --no-simulate --progress --print 'after_move:已下載：%(filepath)s'
)
if [[ "${VIDEO_PROGRESS:-}" == 1 ]]; then
  download_options+=(
    --newline --progress-delta 1
    --progress-template 'download:VIDEO_PROGRESS %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s'
  )
fi

attempt_dir="$(mktemp -d)"
trap 'rm -f -- "$attempt_dir/errors" "$attempt_dir/before_download"; rmdir -- "$attempt_dir"' EXIT

result=0
for url in "$@"; do
  : > "$attempt_dir/before_download"
  primary=("$downloader" "${download_options[@]}" \
    --print-to-file 'before_dl:ready' "$attempt_dir/before_download" -- "$url")
  download_status=0
  if [[ "${VIDEO_PROGRESS:-}" == 1 ]]; then
    "${primary[@]}" 2>&1 | tee "$attempt_dir/errors" || download_status=$?
  else
    "${primary[@]}" 2> "$attempt_dir/errors" || download_status=$?
    cat "$attempt_dir/errors" >&2
  fi
  if [[ "$download_status" -eq 0 ]]; then
    continue
  fi

  if [[ -s "$attempt_dir/before_download" ]] || \
    ! grep -Eq '^ERROR: .*([Uu]nsupported URL|No video formats found|No formats found|Unable to extract)' "$attempt_dir/errors"; then
    result=$download_status
    continue
  fi

  printf '改用 Playwright 偵測影片來源。\n' >&2
  if media_url="$("$browser_python" "$script_dir/detect-video.py" "$url")"; then
    # Different players often use the same manifest name, such as index.m3u8.
    page_digest="$(printf '%s' "$url" | shasum -a 256)"
    "$downloader" "${download_options[@]}" \
      --output "%(title).45s [browser-${page_digest:0:16}].%(ext)s" \
      -- "$media_url" || result=$?
  else
    result=$?
  fi
done
exit "$result"

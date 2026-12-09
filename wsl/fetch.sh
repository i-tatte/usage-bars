# usage-bars が WSL 内で実行する取得スクリプト。
# exe に埋め込まれ、`wsl.exe -d <distro> -e bash -l -s` の標準入力として渡される。
# どのコマンドもモデルを呼ばない（枠を消費しない）。
export PATH="$HOME/.local/bin:$PATH"

echo "@@agy"
timeout 40 agy -p "/usage" --output-format json </dev/null 2>/dev/null
echo

echo "@@claude"
(cd /tmp && printf '%s\n' '{"type":"control_request","request_id":"usage-bars","request":{"subtype":"get_usage","skip_behaviors":true}}' \
  | timeout 40 claude -p --input-format stream-json --output-format stream-json --verbose \
      --strict-mcp-config --no-session-persistence --settings '{"remoteControlAtStartup":false}' 2>/dev/null)
echo

echo "@@end"

#!/bin/bash
# make_usage_dir <dir>: a fake ~/.claude (projects/p/s1.jsonl) whose timestamps are RELATIVE to now, so checks never age out.
#   a: 30 min ago in10 out100 cw1000 cr10000 (written twice = counts once)  -> 5 h and 7 d, and inside the forecast's last hour
#   b: 2 d ago   in5  out50  cw500  cr5000                                  -> 7 d only
#   c: 10 d ago  in9  out90  cw900  cr9000                                  -> outside both
# expected: 5 h total 11110 (in10 out100 cw1000 cr10000); 7 d total 16665 (in15 out150 cw1500 cr15000)
make_usage_dir() {
  local d="$1/projects/p"; mkdir -p "$d"; local ts
  line() { printf '{"type":"assistant","sessionId":"s1","cwd":"C:/e2e/proj","timestamp":"%s","message":{"id":"%s","model":"claude-sonnet-5-5","usage":{"input_tokens":%s,"output_tokens":%s,"cache_creation_input_tokens":%s,"cache_read_input_tokens":%s}}}\n' "$(date -u -d "$2" +%Y-%m-%dT%H:%M:%S.000Z)" "$1" "$3" "$4" "$5" "$6"; }
  { line a "30 minutes ago" 10 100 1000 10000; line a "30 minutes ago" 10 100 1000 10000; line b "2 days ago" 5 50 500 5000; line c "10 days ago" 9 90 900 9000; } > "$d/s1.jsonl"
  # prod19: the fake session's own transcripts, OUTSIDE both windows (8-9 days) so the totals above stay put. Newest MAIN reply = context 90200;
  # a haiku file under subagents/ is the sub-agent share. (session id fake-0001 is what fake-claude reports, so the host maps it to its own session id)
  lineS() { printf '{"type":"assistant","sessionId":"fake-0001","cwd":"C:/e2e/proj","timestamp":"%s","message":{"id":"%s","model":"%s","usage":{"input_tokens":%s,"output_tokens":%s,"cache_creation_input_tokens":%s,"cache_read_input_tokens":%s}}}
' "$(date -u -d "$2" +%Y-%m-%dT%H:%M:%S.000Z)" "$1" "$7" "$3" "$4" "$5" "$6"; }
  { lineS ctxa "9 days ago" 100 1000 5000 80000 claude-sonnet-5-5; lineS ctxb "8 days ago" 200 800 0 90000 claude-sonnet-5-5; } > "$d/fake-0001.jsonl"
  mkdir -p "$d/fake-0001/subagents"; lineS subx "9 days ago" 3 30 300 3000 claude-haiku-5-5 > "$d/fake-0001/subagents/x.jsonl"
}

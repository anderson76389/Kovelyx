import pathlib, subprocess, tempfile
p=pathlib.Path(__file__).with_name('verify-local-profile-x11.sh')
s=p.read_text();functions=s[s.index('wait_wm(){'):s.index('openbox >"$base/wm.log"')]
with tempfile.TemporaryDirectory() as d:
 script='''set -euo pipefail
work="$1"; scenario="$2"; wm=42; app=99
kill(){ [[ "$scenario" != app_exit || "$2" != 99 ]]; }
sleep(){ :; }
inc(){ local next=1; if [[ -f "$work/$1" ]]; then read -r next < "$work/$1"; next=$((next+1)); fi; printf '%s\\n' "$next" > "$work/$1"; echo "$next"; }
wmctrl(){
 if [[ "$1" == -m ]]; then
   case "$scenario" in wm_timeout) echo 'Name: OtherWM'; return 0;; wm_delay) local attempt; attempt=$(inc identify_calls); if ((attempt < 4)); then return 1; fi;; esac
   echo 'Name: Openbox'; return 0
 fi
 local count; count=$(inc client_calls)
 case "$scenario" in
   wm_delay) return 0;;
   no_initial_list) if ((count < 3)); then echo 'Transient missing client list' >&2; return 1; fi; echo '0x002 0 99 host candidate';;
   wm_timeout) echo 'Transient missing client list' >&2; return 1;;
   app_delay) case "$count" in 1|3) echo 'Transient missing client list' >&2; return 1;; 2) echo '0x001  0  123 unknown wrong-owner';; *) printf '0x002 0 99 unrelated title\\n';; esac;;
   wrong_owner) echo '0x001 0 123 host other';;
   map_timeout) echo '0x002 0 99 host candidate';;
 esac
}
xwininfo(){
 [[ "$2" == 0x002 ]] || { echo 'UNEXPECTED WINDOW READ'; return 1; }
 local count; count=$(inc map_calls)
 if [[ "$scenario" == map_timeout || "$count" == 1 ]]; then echo 'Map State: IsUnMapped'; else echo 'Map State: IsViewable'; fi
}
''' + functions + '''
case "$scenario" in wm*) wait_wm;; no_initial_list) wait_wm; wait_app_window; [[ "$win" == 0x002 ]];; *) wait_app_window; [[ "$win" == 0x002 ]];; esac
'''
 for scenario,expected,message in [('wm_delay',0,'initial client list readable'),('wm_timeout',1,'openbox_identified=0'),('no_initial_list',0,'viewable client window'),('app_delay',0,'viewable client window'),('wrong_owner',1,'matching_pid_seen=0'),('map_timeout',1,'matching_pid_seen=1'),('app_exit',1,'exited before mapping')]:
  path=pathlib.Path(d)/scenario;path.mkdir();r=subprocess.run(['bash','-c',script,'test',str(path),scenario],capture_output=True,text=True)
  assert r.returncode==expected and message in r.stderr,(scenario,r.returncode,r.stdout,r.stderr)
  if scenario == 'no_initial_list': assert 'initial client list not yet readable. Launch only.' in r.stderr
  assert 'Transient missing client list' not in r.stderr and 'unknown wrong-owner' not in r.stderr
  print(scenario,'PASS')

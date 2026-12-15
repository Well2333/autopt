#!/usr/bin/env python3
"""Release-only local lifecycle verification. Run from repository root.
Needs Python 3 + PyYAML; AUTOPT_SMOKE_BINARY optionally overrides target/release/autopt.
All downloader/site endpoints point to an ephemeral localhost server. No live writes.
"""
import http.server, threading, json, urllib.parse, urllib.request, socket, subprocess, tempfile, os, time, pathlib, yaml
lock=threading.RLock(); calls=[]
torrents=[]
for i in range(8):
 download=i>=6
 torrents.append(dict(hash=f'{i:040x}',name=f'fixture-{i}',size=10737418240,progress=.8 if download else 1.0,state='forcedDL' if download else 'forcedUP',uploaded=0,ratio=1,seeding_time=100000,upspeed=100000 if i==0 else 0,dlspeed=100000 if download else 0,tracker='https://tracker.m-team.cc/announce',comment=str(100+i),num_complete=10,num_incomplete=10 if i==0 or download else 0,availability=2,tags='autopt, autopt:mteam, autopt:acct:test, dlrate_free, '+('autopt:dlforce' if download else 'autopt:forced'),save_path='/test',last_activity=int(time.time())))
lifecycle_kinds = ['hard_incomplete','soft_incomplete','hard_queued','hard_autoheld','manual','protected','error','foreign','readded','productive']
now=int(time.time())
for i, kind in enumerate(lifecycle_kinds,start=40):
 t=dict(torrents[1]); t.update(hash=f'{i:040x}', name='fixture-'+kind, state='stalledUP', tags='autopt, autopt:mteam, autopt:acct:test, dlrate_free, autopt:up', comment=str(100+i), seeding_time=0, completion_on=0, added_on=50)
 if kind.endswith('incomplete'):t.update(progress=.25,state='stalledDL',dlspeed=0)
 if kind=='hard_queued':t['state']='queuedUP'
 if kind=='hard_autoheld':t.update(state='stoppedUP',tags=t['tags']+', autopt:queue-held')
 if kind=='manual':t['state']='stoppedUP'
 if kind=='protected':t['tags']+=', autopt:protected'
 if kind=='error':t['state']='missingFiles'
 if kind=='foreign':t['tracker']='https://tracker.example.invalid/announce'
 if kind=='readded':t['added_on']=now
 if kind=='productive':t['uploaded']=10000000
 torrents.append(t)
torrents.append(dict(hash='f'*40,name='external',size=1073741824,progress=1,state='uploading',tags='',tracker='https://tracker.m-team.cc/announce',upspeed=1))
prefs=dict(queueing_enabled=True,max_active_downloads=1,max_active_uploads=2,max_active_torrents=3,dont_count_slow_torrents=False)
class Handler(http.server.BaseHTTPRequestHandler):
 def log_message(self,*args): pass
 def respond(self,data,status=200):
  body=data if isinstance(data,bytes) else json.dumps(data).encode(); self.send_response(status);self.send_header('Content-Type','application/json');self.send_header('Content-Length',str(len(body)));self.end_headers();self.wfile.write(body)
 def do_GET(self):
  path=urllib.parse.urlparse(self.path).path
  with lock:
   if path.endswith('/preferences'): self.respond(prefs)
   elif path.endswith('/version'): self.respond(b'v5.2.0')
   elif path.endswith('/info') and '/torrents/' in path:
    # Model the native queue filling freed slots; force-start is outside it.
    active=[t for t in torrents if not any(s in t['state'].lower() for s in ['queued','stop','paus'])]
    for t in torrents:
     if t['state'].startswith('queued') and len(active)<3:
      d=t['progress']<1; same=sum((x['progress']<1)==d for x in active)
      if same<(1 if d else 2): t['state']='downloading' if d else 'uploading';active.append(t)
    self.respond(torrents)
   elif path.endswith('/info') and '/transfer/' in path: self.respond(dict(up_info_speed=100001,dl_info_speed=100000,up_rate_limit=1000000,dl_rate_limit=10000000))
   elif path.endswith('/maindata'):self.respond(dict(server_state=dict(free_space_on_disk=10**13)))
   elif path.endswith('/trackers'):self.respond([dict(url='https://tracker.m-team.cc/announce',status=2,msg='Working')])
   elif path.endswith('/tags'):self.respond(sorted({s.strip() for t in torrents for s in t.get('tags','').split(',') if s.strip()}))
   elif path.endswith('/files'):self.respond([])
   elif path.endswith('/properties'):self.respond(dict(comment='101'))
   else:self.respond({},404)
 def do_POST(self):
  path=urllib.parse.urlparse(self.path).path; body=self.rfile.read(int(self.headers.get('Content-Length','0')))
  if path.endswith('/login'):self.respond(b'',204);return
  if path=='/api/torrent/search':self.respond(dict(code='0',data=dict(data=[],total=0)));return
  if path=='/api/member/profile':self.respond(dict(code='0',data=dict(memberCount=dict(uploaded=100000000000,downloaded=1,bonus=10))));return
  form=urllib.parse.parse_qs(body.decode()); hashes=form.get('hashes',[''])[0].split('|'); tags=form.get('tags',[''])[0].split(',')
  with lock:
   calls.append(path)
   if path.endswith('/delete'):
    assert form.get('deleteFiles')==['true']
    torrents[:]=[t for t in torrents if t['hash'] not in hashes]
    self.respond(b'');return
   for t in torrents:
    if t['hash'] not in hashes: continue
    current={x.strip() for x in t.get('tags','').split(',') if x.strip()}
    if path.endswith('/addTags'):current.update(tags);t['tags']=', '.join(sorted(current))
    elif path.endswith('/removeTags'):current.difference_update(tags);t['tags']=', '.join(sorted(current))
    elif path.endswith('/setForceStart'):
     assert form.get('value')==['false'],'queue must not force-start'
     t['state']='queuedDL' if t['progress']<1 else 'queuedUP'
    elif path.endswith('/stop'):t['state']='stoppedDL' if t['progress']<1 else 'stoppedUP'
    elif path.endswith('/start'):t['state']='queuedDL' if t['progress']<1 else 'queuedUP'
   self.respond(b'')
server=http.server.ThreadingHTTPServer(('127.0.0.1',0),Handler);threading.Thread(target=server.serve_forever,daemon=True).start()
backend=f'http://127.0.0.1:{server.server_port}'
with tempfile.TemporaryDirectory(prefix='autopt-queue-smoke-') as tmp:
 token='local-smoke-token'
 cfg=dict(global_=None)
 cfg={'global':{'api_token':token,'update':{'auto_check':False}},'site_types':[{'kind':'mteam','api_base':backend,'deep_scan_cron':'','hnr_min_seed_secs':0,'monitor_cron':'*/5 * * * * *'}],'accounts':[{'id':'test','kind':'mteam','api_key':'test-fixture','auto_tune':False,'downloaders':[{'id':'q','kind':'qbittorrent','url':backend,'preference':'prefer_bonus','accepts':'upload_only','capacity_cap':1000*1073741824,'reclaim_strategy':'active','prune_out_of_slot_regulars':False,'file_optimize':'off'}]}]}
 pathlib.Path(tmp,'config.yaml').write_text(yaml.safe_dump(cfg))
 records=[]
 for t in torrents:
  if t['name'].removeprefix('fixture-') not in lifecycle_kinds: continue
  born=now-7200 if t['name']=='fixture-soft_incomplete' else now-172900
  record=dict(first_seen=born,last_seen=now-60,last_useful=born,idle_observed=10000 if t['name']=='fixture-soft_incomplete' else 0,uploaded=0,serving=t['name']=='fixture-soft_incomplete',added_at=50)
  records.append([['test','q',t['hash']],record])
 pathlib.Path(tmp,'upload-lifecycle.json').write_text(json.dumps(records));pathlib.Path(tmp,'upload-lifecycle.json').chmod(0o600)

 with socket.socket() as s:s.bind(('127.0.0.1',0));port=s.getsockname()[1]
 env=os.environ.copy()
 for key in ['MTEAM_API_KEY','QBIT_URL','QBIT_USER','QBIT_PASS','AUTOPT_WEB_DIR']:env.pop(key,None)
 env.update(AUTOPT_DATA_DIR=tmp,AUTOPT_ADDR=f'127.0.0.1:{port}')
 with pathlib.Path(tmp,'stdout.log').open('w') as log:
  proc=subprocess.Popen([os.environ.get('AUTOPT_SMOKE_BINARY','./target/release/autopt')],env=env,stdout=log,stderr=log)
  try:
   url=f'http://127.0.0.1:{port}'
   for _ in range(150):
    if proc.poll() is not None:raise RuntimeError('backend exited')
    try:
     with urllib.request.urlopen(urllib.request.Request(url+'/api/dashboard',headers={'Authorization':'Bearer '+token}),timeout=2) as r:dash=json.load(r)
     with lock:held=sum('autopt:queue-held' in t.get('tags','') for t in torrents)
     if held>=5 and not any(t['name'] in ['fixture-hard_incomplete','fixture-soft_incomplete','fixture-hard_queued','fixture-hard_autoheld'] for t in torrents) and dash['accounts'][0]['downloaders'][0].get('queue') is not None:break
    except (OSError,IndexError,KeyError):pass
    time.sleep(.1)
   else:raise RuntimeError('queue startup timeout')
   with urllib.request.urlopen(backend+'/api/v2/torrents/info',timeout=2) as r:final=json.load(r)
   active=[t for t in final if not any(s in t['state'].lower() for s in ['queued','stop','paus'])]
   assert len(final)==15, ('remaining', [t['name'] for t in final], 'delete-count',sum(x.endswith('/delete') for x in calls))
   assert len([t for t in active if t['tracker']=='https://tracker.m-team.cc/announce' and 'autopt:protected' not in t.get('tags','')])<=3
   assert sum(t['progress']<1 for t in active)<=1
   # protected forced session can reserve native capacity; scheduler caps checked by separate queue integration
   assert final[-1]['tags']=='' and final[-1]['state']=='uploading'
   by_name={t['name']:t for t in final}
   assert all('fixture-'+k not in by_name for k in ['hard_incomplete','soft_incomplete','hard_queued','hard_autoheld'])
   assert all('fixture-'+k in by_name for k in ['manual','protected','error','foreign','readded','productive'])
   assert pathlib.Path(tmp,'upload-lifecycle.json').exists()
   assert dash['accounts'][0]['downloaders'][0]['managed_budget']['limit']==48

   assert dash['accounts'][0]['downloaders'][0]['queue']['max_downloads']==1
   with urllib.request.urlopen(urllib.request.Request(url+'/api/config',headers={'Authorization':'Bearer '+token}),timeout=2) as r:normal=json.load(r)
   d=normal['accounts'][0]['downloaders'][0]
   assert d['preference']=='upload_only' and 'accepts' not in d
   migrated=yaml.safe_load(pathlib.Path(tmp,'config.yaml').read_text())
   expected=json.loads(json.dumps(cfg))
   expected['accounts'][0]['downloaders'][0]['preference']='upload_only'
   expected['accounts'][0]['downloaders'][0].pop('accepts')
   assert migrated==expected
   assert yaml.safe_load(pathlib.Path(tmp,'config.yaml.bak').read_text())==cfg
   with urllib.request.urlopen(url+'/',timeout=2) as r:assert b'<html' in r.read()
   try:urllib.request.urlopen(url+'/api/config',timeout=2);raise AssertionError('missing auth')
   except urllib.error.HTTPError as e:assert e.code==401
   print('PASS: unfinished soft/hard retirement; native queued and strategy-held hard expiry across restart; manual/protected/error/foreign/readded/productive preserved; settings-derived budget; auth and legacy migration')
  finally:
   proc.terminate();proc.wait(timeout=5)
server.shutdown();server.server_close()

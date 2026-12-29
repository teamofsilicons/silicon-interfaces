#!/usr/bin/env python3
"""Run the isolated Interfaces acceptance stack. All identities and deliveries are local fixtures."""
import argparse,json,os,secrets,subprocess,sys,time,urllib.request
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
ACCOUNTS=ROOT.parent/'silicon-accounts'
STATE=ROOT/'.dev'
STATE.mkdir(exist_ok=True,mode=0o700)
os.chmod(STATE,0o700)
RUNTIME=STATE/'runtime.json'
if not RUNTIME.exists():
    fd=os.open(RUNTIME,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
    with os.fdopen(fd,'w') as f:json.dump({'internal_token':secrets.token_urlsafe(40),'seal_key':secrets.token_urlsafe(40)},f)
config=json.loads(RUNTIME.read_text())
env=os.environ.copy()
env.update({'ACCOUNTS_PORT':'8760','ACCOUNTS_API_PORT':'8759','MOCK_OIDC_PORT':'8761','MOCK_MESSAGING_PORT':'8762','FAKE_APPS_PORT':'8763','MOCK_IRIS_PORT':'8764','DEVELOPER_PORT':'8765','APPS_API_PORT':'8766','ACCOUNTS_PGPORT':'5557','ACCOUNTS_PGDATA':str(STATE/'pg'),'ACCOUNTS_DB_NAME':'accounts_interfaces','ACCOUNTS_INTERNAL_TOKEN':config['internal_token'],'ACCOUNTS_INTERFACES_INTERNAL_TOKEN':config['internal_token'],'CELLS_API_URL':'http://127.0.0.1:8674','CARGO_TARGET_DIR':str(ACCOUNTS/'target/integration'),'SILICON_APPS_DIR':str(ROOT.parent/'silicon-apps'),'APPS_SERVER_BIN':str(ROOT.parent/'silicon-apps/target/debug/apps-server')})
env.update({'INTERFACES_DATABASE_URL':'postgres://postgres@127.0.0.1:5557/silicon_interfaces','SILICON_ACCOUNTS_BACKEND_URL':'http://localhost:8759','SILICON_ORGANIZATIONS_BACKEND_URL':'http://localhost:8660','SILICON_INTERFACES_BACKEND_URL':'http://localhost:8670','INTERFACES_BIND':'127.0.0.1:8670','INTERFACES_UPLOADS_BUCKET':'interfaces-dev','INTERFACES_S3_URL':'http://127.0.0.1:9090','AWS_ACCESS_KEY_ID':'made-up','AWS_SECRET_ACCESS_KEY':'made-up','INTERFACES_SEAL_KEY':config['seal_key'],'INTERFACES_ALLOW_LOCAL_URLS':'true'})
def healthy(url):
    try:
        with urllib.request.urlopen(url,timeout=2) as r:return r.status==200
    except Exception:return False

def start(name,args,cwd,extra,url):
    pidfile=STATE/(name+'.pid')
    if healthy(url): print(name+': already healthy');return
    if pidfile.exists():
        pid=int(pidfile.read_text())
        try:os.kill(pid,0)
        except ProcessLookupError:pass
        else:raise SystemExit(f'{name}: PID {pid} exists but is not healthy. Inspect its log before restarting.')
    with (STATE/(name+'.log')).open('ab') as log:
        p=subprocess.Popen(args,cwd=cwd,env={**env,**extra},stdout=log,stderr=log,start_new_session=True)
    pidfile.write_text(str(p.pid))
    for _ in range(40):
        if healthy(url):print(name+': ready at '+url);return
        if p.poll() is not None:raise SystemExit(f'{name} stopped. Inspect .dev/{name}.log')
        time.sleep(.5)
    print(f'{name}: started PID {p.pid}; readiness pending, inspect .dev/{name}.log')

a=argparse.ArgumentParser();a.add_argument('command',choices=['accounts','database','api','site','status']);a.add_argument('--no-build',action='store_true');args=a.parse_args()
if args.command=='accounts':
    command=['bash','scripts/dev.sh','--detach','--apps=on']
    if args.no_build:command+=['--no-build']
    with (STATE/'accounts-launch.log').open('ab') as log:
        result=subprocess.run(command,cwd=ACCOUNTS,env=env,stdout=log,stderr=log)
    if result.returncode:raise SystemExit('Accounts stack failed. Inspect .dev/accounts-launch.log')
    print('Accounts http://localhost:8760; Developer http://localhost:8765; Apps http://localhost:8766')
elif args.command=='database':
    pg=Path('/opt/homebrew/opt/postgresql@16/bin')
    subprocess.run(['bash',str(ACCOUNTS/'scripts/dev-db.sh')],env=env,check=True)
    check=subprocess.check_output([str(pg/'psql'),'-h','127.0.0.1','-p','5557','-U','postgres','-d','postgres','-Atc',"SELECT 1 FROM pg_database WHERE datname='silicon_interfaces'"],text=True)
    if not check.strip():subprocess.run([str(pg/'createdb'),'-h','127.0.0.1','-p','5557','-U','postgres','silicon_interfaces'],check=True)
    print('Interfaces database ready')
elif args.command=='api':
    if not args.no_build:subprocess.run(['cargo','build','--workspace','--quiet'],cwd=ROOT,check=True)
    subprocess.run([str(ROOT/'target/debug/interfaces-api'),'migrate'],cwd=ROOT,env=env,check=True)
    start('api',[str(ROOT/'target/debug/interfaces-api'),'serve'],ROOT,{},'http://localhost:8670/health/ready')
elif args.command=='site':
    start('site',['node','server.mjs'],ROOT/'web',{'PORT':'8671','SILICON_DEVELOPERS_URL':'http://localhost:8765'},'http://localhost:8671')
else:
    for name,url in [('accounts','http://localhost:8759/v1/meta'),('developer','http://localhost:8765'),('interfaces','http://localhost:8670/health/ready'),('site','http://localhost:8671')]:print(name+': '+('healthy' if healthy(url) else 'not ready'))

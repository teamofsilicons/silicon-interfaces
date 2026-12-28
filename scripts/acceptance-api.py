#!/usr/bin/env python3
"""Real local Accounts/Apps/Interfaces acceptance. Uses synthetic fixture accounts only."""
import base64,json,os,secrets,urllib.request,urllib.error,urllib.parse,uuid
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
A='http://localhost:8760'; I='http://localhost:8670'; P='http://localhost:8766'
results=[]
service_secret=None
def request(base,path,body=None,token=None,key=None,method=None,raw=None,extra=None):
    headers={'Content-Type':'application/json'}
    if token:headers['Authorization']='Bearer '+token
    if body is not None or raw is not None:headers['Idempotency-Key']=key or str(uuid.uuid4())
    if extra:headers.update(extra)
    data=raw if raw is not None else None if body is None else json.dumps(body).encode()
    req=urllib.request.Request(base+path,data=data,headers=headers,method=method)
    try:
        with urllib.request.urlopen(req,timeout=40) as r:
            data=r.read();return r.status,json.loads(data) if 'application/json' in r.headers.get('Content-Type','') else data
    except urllib.error.HTTPError as e:
        data=e.read()
        try:data=json.loads(data)
        except ValueError:pass
        return e.code,data

def ok(*args,**kwargs):
    status,data=request(*args,**kwargs)
    assert status<400,(args[1],status,data.get('error') if isinstance(data,dict) else str(data)[:200])
    return data

def check(label,condition):
    assert condition,label
    results.append({'check':label,'passed':True});print('PASS',label,flush=True)

def login(email):
    challenge=ok(A,'/v1/cli/login/start',{'email':email})
    outbox=ok(A,'/v1/dev/outbox?to='+urllib.parse.quote(email)+'&limit=5')
    code=next(x['code'] for x in outbox['items'] if x.get('code'))
    first=ok(A,'/v1/cli/login/verify',{'challenge_id':challenge['challenge_id'],'code':code,'client_label':'Interfaces isolated acceptance'})
    slt=ok(A,'/v1/me/short-lived-tokens',{'app_id':'silicon-interfaces'},first['access_token'])
    form=urllib.parse.urlencode({'grant_type':'urn:silicon:params:oauth:grant-type:slt','slt':slt['slt'],'client_id':'silicon-interfaces'}).encode()
    pair=ok(A,'/v1/oauth/token',raw=form,extra={'Content-Type':'application/x-www-form-urlencoded','Authorization':'Basic '+base64.b64encode(('silicon-interfaces:'+service_secret).encode()).decode()})
    return pair['access_token']

def run():
    global service_secret
    runtime=json.loads((ROOT/'.dev/runtime.json').read_text())
    if 'app_secret' not in runtime:
        runtime['app_secret']='sa_app_'+secrets.token_urlsafe(32)
        (ROOT/'.dev/runtime.json').write_text(json.dumps(runtime))
    service_secret=runtime['app_secret']
    ok(A,'/v1/internal/apps/sync',{'apps':[{'app_id':'silicon-interfaces','name':'Silicon Interfaces','owner_id':'c:saket','owner_email':'saketdev12@example.test','secret':service_secret}]},runtime['internal_token'])
    token=login('saketdev12@example.test'); outsider=login('shubhastro2@example.test')
    me=ok(I,'/v1/me',token=token);check('Live Interfaces service session is accepted',bool(me['account']['uuid']))
    name='qa-'+uuid.uuid4().hex[:10];body={'interface_id':name,'name':'Acceptance Interface','app_ids':['briefcase','dm']};key=str(uuid.uuid4())
    made=ok(I,'/v1/interfaces',body,token,key);i=made['interface'];check('Interface created with a one-time secret',bool(made['interface_secret']))
    check('Creation retry returns the same secret',made==ok(I,'/v1/interfaces',body,token,key))
    check('Draft is private',request(I,'/v1/interfaces/'+name)[0]==404)
    check('Outsider cannot manage draft',request(I,'/v1/interfaces/'+name,{'revision':1,'name':'Stolen'},outsider,method='PATCH')[0]==403)
    check('Cannot grant self trusted tier',request(I,'/v1/interfaces/'+name,{'revision':1,'kind':'trusted'},token,method='PATCH')[0]==403)
    rejected=request(I,'/v1/interfaces/'+name,{'revision':1,'signin_config':{'google':{'client_secret':'nonsecret-local-rejection-fixture'}}},token,method='PATCH')
    check('Provider credential fields are rejected before a pending save',rejected[0]==422 and ok(I,'/v1/interfaces/'+name,token=token)['interface']['pending_operation'] is None)
    patch={'revision':1,'description':'A local end-to-end test.','logo_url':'https://example.com/logo.png','website_url':'https://example.com','platforms':['web'],'redirect_uris':['http://localhost:8672/callback']};key=str(uuid.uuid4())
    edited=ok(I,'/v1/interfaces/'+name,patch,token,key,method='PATCH');i=edited['interface']
    check('Settings save and replay are idempotent',edited==ok(I,'/v1/interfaces/'+name,patch,token,key,method='PATCH'))
    check('Stale edits are rejected',request(I,'/v1/interfaces/'+name,{'revision':1,'name':'Stale'},token,method='PATCH')[0]==409)
    published=ok(I,f'/v1/interfaces/{name}/publish',{'revision':i['revision']},token)['interface'];i=published
    public=ok(I,'/v1/interfaces/'+name)['interface'];check('Published interface is discoverable without trust state','kind' not in public and public['name']=='Acceptance Interface')
    check('Search finds the published interface',any(x['interface_id']==name for x in ok(I,'/v1/interfaces?q='+name)['interfaces']))
    check('Last creator cannot leave',request(I,f'/v1/interfaces/{name}/leave',{'revision':i['revision']},token)[0]==409)
    inv=ok(I,f'/v1/interfaces/{name}/invites',{'target':'c:shubham'},token)['invite']
    check('Invited account sees invitation',any(x['id']==inv['id'] for x in ok(I,'/v1/me',token=outsider)['invites']))
    ok(I,f'/v1/invites/{inv["id"]}/accept',{},outsider)
    i=ok(I,'/v1/interfaces/'+name,token=outsider)['interface'];check('Accepted creator can manage interface',len(i['creators'])==2)
    content=b'local release fixture, not a runnable binary';upload=ok(I,f'/v1/interfaces/{name}/uploads?category=release',token=token,raw=content,extra={'Content-Type':'application/octet-stream','X-Filename':'fixture.zip'})['upload']
    check('Unreleased upload stays private on a published interface',request(I,urllib.parse.urlsplit(upload['url']).path)[0]==401)
    i=ok(I,f'/v1/interfaces/{name}/releases',{'revision':i['revision'],'version':'0.1.0','notes':'Fixture','assets':[{'platform':'windows','upload_id':upload['id']}]},token)['interface']
    check('Published release download preserves exact bytes',ok(I,urllib.parse.urlsplit(upload['url']).path)==content)
    check('Leave receipt contains no removed creator data',ok(I,f'/v1/interfaces/{name}/leave',{'revision':i['revision']},outsider)=={'left':True})
    i=ok(I,'/v1/interfaces/'+name,token=token)['interface']
    check('Creator removal revokes management access',request(I,'/v1/interfaces/'+name,{'revision':i['revision'],'name':'Removed'},outsider,method='PATCH')[0]==403)
    old_secret=made['interface_secret'];rotation_body={'revision':i['revision']};key=str(uuid.uuid4());rotated=ok(I,f'/v1/interfaces/{name}/rotate-secret',rotation_body,token,key);i=rotated['interface']
    check('Secret rotation changes secret and survives retry',old_secret!=rotated['interface_secret'] and rotated==ok(I,f'/v1/interfaces/{name}/rotate-secret',rotation_body,token,key))
    ok(I,f'/v1/interfaces/{name}/unpublish',{'revision':i['revision']},token)
    check('Unpublishing removes catalog and downloads',request(I,'/v1/interfaces/'+name)[0]==404 and request(I,urllib.parse.urlsplit(upload['url']).path)[0]==401)
    (ROOT/'.dev/acceptance-api-results.json').write_text(json.dumps({'interface_id':name,'checks':results},indent=2))
    print(f'{len(results)} API checks passed; fixture retained as a draft: {name}')
if __name__=='__main__':run()

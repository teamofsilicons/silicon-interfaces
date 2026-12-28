// Local manual acceptance interface. Tokens never appear in output or server logs.
import http from 'node:http';
import {readFileSync} from 'node:fs';
const page=readFileSync(new URL('./qa-client.html',import.meta.url));
const targets={'silicon-apps':['http://localhost:8766','/v1/apps?mine=true'],'silicon-interfaces':['http://localhost:8670','/v1/me']};
http.createServer(async(req,res)=>{
 if(req.url==='/probe'&&req.method==='POST'){
  if(req.headers.origin!=='http://localhost:8672'){res.writeHead(403);return res.end();}
  const chunks=[];let size=0;for await(const c of req){size+=c.length;if(size>50000){res.writeHead(413);return res.end();}chunks.push(c);}
  try{const body=JSON.parse(Buffer.concat(chunks));const target=targets[body.app_id];if(!target){res.writeHead(422);return res.end();}
   const r=await fetch(target.join(''),{headers:{Authorization:`Bearer ${body.access_token}`}});const data=await r.json();
   res.writeHead(200,{'Content-Type':'application/json','Cache-Control':'no-store'});return res.end(JSON.stringify({app_id:body.app_id,status:r.status,accepted:r.ok,result:r.ok?(body.app_id==='silicon-apps'?{count:data.apps?.length??0}:{account:data.account?.id}):{error:data.error?.code}}));
  }catch{res.writeHead(502);return res.end('{}');}
 }
 res.writeHead(200,{'Content-Type':'text/html','Cache-Control':'no-store','Referrer-Policy':'no-referrer','X-Content-Type-Options':'nosniff'});res.end(page);
}).listen(8672,'127.0.0.1',()=>console.log('Manual interface client ready at http://localhost:8672'));

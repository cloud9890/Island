import {createServer} from 'node:http';
import {readFile,stat} from 'node:fs/promises';
import {createReadStream} from 'node:fs';
import {extname} from 'node:path';
const types={'.html':'text/html; charset=utf-8','.js':'text/javascript','.css':'text/css','.webp':'image/webp','.svg':'image/svg+xml','.woff2':'font/woff2','.txt':'text/plain','.xml':'application/xml'};
const port=Number(process.env.PORT || 4417);
Object.assign(types,{'.mp4':'video/mp4','.webm':'video/webm','.png':'image/png','.zip':'application/zip'});
createServer(async (req,res)=>{
  const path=new URL(req.url,'http://localhost').pathname;
  try{
    if(!/^\/(?:(?:assets|downloads)\/)?[\w.-]*$/.test(path))throw Error();
    const file=path==='/'?'/index.html':path;
    const meta=await stat('dist'+file);
    if(!meta.isFile())throw Error();
    const size=meta.size;
    const range=/^bytes=(\d+)-(\d*)$/.exec(req.headers.range||'');
    const start=range?Number(range[1]):0;
    const end=range?.[2]?Math.min(size-1,Number(range[2])):size-1;
    if(start>end)return res.writeHead(416,{'Content-Range':'bytes */'+size}).end();
    res.setHeader('Accept-Ranges','bytes');
    if(range)res.setHeader('Content-Range','bytes '+start+'-'+end+'/'+size);
    res.writeHead(range?206:200,{'Content-Type':types[extname(file)]||'application/octet-stream','Content-Length':end-start+1});
    if(req.method==='HEAD')return res.end();
    createReadStream('dist'+file,{start,end}).on('error',()=>res.destroy()).pipe(res);
  }catch{
    res.writeHead(404,{'content-type':types['.html']}).end(await readFile('dist/404.html'));
  }
}).listen(port,'127.0.0.1',()=>console.log('Preview on http://127.0.0.1:'+port));

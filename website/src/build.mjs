import {build} from 'esbuild';
import sharp from 'sharp';
import {mkdir,writeFile,copyFile,rename,rm,readdir} from 'node:fs/promises';
import {version,files,bundled} from './content.mjs';
import {render} from './template.mjs';
const url=process.env.SITE_URL?new URL(process.env.SITE_URL).href.replace(/\/?$/,'/'):'';
await mkdir('dist/assets',{recursive:true});
if (!url) await rm('dist/sitemap.xml',{force:true});
await build({entryPoints:['src/app.js'],bundle:true,minify:true,format:'iife',outfile:'dist/island.js',target:['es2021'],loader:{'.woff2':'dataurl'},external:['assets/*']});
await rename('dist/island.css','dist/site.css');
for(const old of ['cover.svg','mark.svg','dm.woff2'])await rm('dist/assets/'+old,{force:true});
await sharp('assets/logo.png').resize(256,256,{fit:'contain',background:'#0000'}).png().toFile('dist/assets/logo.png');
for(const file of await readdir('assets/footage')){
  if(/\.(png|webp|mp4|webm)$/.test(file))await copyFile('assets/footage/'+file,'dist/assets/'+file);
}
await mkdir('dist/downloads',{recursive:true});
if(!bundled)console.warn('No complete Windows package set. Linking to the GitHub releases page.');
for(const file of bundled?files:[]){
  await copyFile('../app/'+version+'/'+file,'dist/downloads/'+file);
}
const fonts='node_modules/@fontsource-variable/dm-sans/';
await copyFile(fonts+'LICENSE','dist/assets/DM-Sans-LICENSE');
await sharp('assets/sky.png').webp({quality:92,effort:5}).toFile('dist/assets/sky.webp');
for(const page of ['index','guide','404']) await writeFile('dist/'+page+'.html',render(page,url));
await writeFile('dist/robots.txt','User-agent: *\nAllow: /\n'+(url?'Sitemap: '+url+'sitemap.xml\n':''));
if(url)await writeFile('dist/sitemap.xml','<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9"><url><loc>'+url+'</loc></url><url><loc>'+url+'guide.html</loc></url></urlset>');

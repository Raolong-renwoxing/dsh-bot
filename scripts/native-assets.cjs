// Extract the two original WebPs and the exact icon geometry shipped with the React app.
const fs = require("node:fs");
const { join } = require("node:path");
const root = join(__dirname, "../desktop");
const dest = join(root,"native/assets");
fs.mkdirSync(dest,{recursive:true});
const src = fs.readFileSync(join(root,"src/lib/avatars.ts"),"utf8");
for (const id of ["whale-controller","penguin-detective"]) {
  const data = src.split('id: "' + id + '"')[1].match(/base64,([^']+)/)[1];
  fs.writeFileSync(join(dest,id+".webp"), Buffer.from(data,"base64"));
}
const lucide = join(root,"node_modules/lucide-react");
const icons = require(lucide);
fs.copyFileSync(join(lucide,"LICENSE"),join(dest,"LUCIDE-LICENSE.txt"));
const names = `bot message-circle wrench shield-check moon sun x check refresh-cw copy unplug terminal plus calendar-clock play arrow-left arrow-right folder-open rotate-cw
eye eye-off arrow-up arrow-down arrow-up-right command menu minus square settings shield-alert triangle-alert folder chevron-down chevron-right chevron-left search sparkle sparkles
clock circle-check list-checks file-diff archive trash-2 ellipsis square-terminal clipboard-check rotate-ccw pause power compass panels-top-left calendar-days loader-circle sliders-horizontal send`.split(/\s+/);
for (const name of names) {
  const key = name.replace(/(^|-)([a-z0-9])/g,(_,prefix,c)=>c.toUpperCase());
  const { iconNode } = icons[key].render({},null).props;
  const body = iconNode.map(([tag,{key,...attrs}])=>"<"+tag+" "+Object.entries(attrs).map(([k,v])=>k+'="'+v+'"').join(" ")+"/>").join("");
  fs.writeFileSync(join(dest,name+".svg"),'<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">'+body+"</svg>\n");
}

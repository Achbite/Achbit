import test from 'node:test';
import assert from 'node:assert/strict';
import { loadGuiModule } from './gui-projection-contract.mjs';

test('only an explicit bounded v1 design produces host tools; invalid declarations leave the canvas alone', async t => {
  const { parsePreviewDesign, initialPreviewView } = await loadGuiModule(t, '/src/components/local-agent/previewDesign.ts');
  const read = object => parsePreviewDesign(JSON.stringify({version:1, ...object}));
  const a = {id:'a',label:'A'}, b = {id:'b',label:'B'};
  const fields = [{...a,type:'range',min:1,max:5,default:3}, {...b,type:'color',default:'#AABBCC'},
    {id:'tier',label:'Model',type:'choice',options:['Lite','Plus'],default:'Plus'}, {id:'flag',label:'Labels',type:'toggle',default:false}];
  const design = read({pages:[a,b],controls:fields,navigation:'segments',applicationUrl:'https://example.org/demo'});
  assert.equal(design.controls[0].step,1); assert.equal(design.applicationUrl,'https://example.org/demo');
  assert.deepEqual(initialPreviewView(design), {page:'a',values:{a:3,b:'#aabbcc',tier:'Plus',flag:false}});
  assert.deepEqual(initialPreviewView(read({controls:[fields[1]]})), {page:null,values:{b:'#aabbcc'}});
  for (const invalid of [{}, {version:2,pages:[a]}, {pages:[a,a]}, {pages:[{...a,id:'__proto__'}]},
    {pages:Array.from({length:33},(_,i)=>({...a,id:'p'+i}))}, {pages:[a],navigation:[]}, {controls:[{...fields[0],default:2.5}]},
    {controls:[{...fields[2],default:'Max'}]}, {controls:[{...fields[1],default:'red'}]}, {controls:[{...fields[3],default:'true'}]},
    {controls:[...fields,fields[0]]}, {applicationUrl:'file:///private/demo.html'}, {applicationUrl:'https://username@example.org'}]) {
    assert.equal(read(invalid), null, JSON.stringify(invalid));
  }
  for (const source of [null, '{', ' '.repeat(32769)]) assert.equal(parsePreviewDesign(source), null);
});

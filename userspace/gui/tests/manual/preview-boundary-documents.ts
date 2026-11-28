// Local document fixtures. No Host bridge, real resources, or external URLs.
const doc = (style: string, body: string, script = '') => `<!doctype html><meta charset="utf-8"><style>html,body{margin:0}*{box-sizing:border-box}${style}</style>${body}<script>${script}</script>`;
export const boundaryDocuments: Record<string, string> = {
  // A late resize-driven grid decision at the *same* viewport must not reinstate a cap.
  responsive: doc('main{width:var(--fixture-width,505px);height:100px}input{width:80%;max-width:210px}', '<main><input id="draft" value="safe draft"></main>', `function fit(){document.body.style.setProperty('--fixture-width',(innerWidth>650?505:340)+'px');requestAnimationFrame(()=>requestAnimationFrame(()=>document.body.style.setProperty('--fixture-width',(innerWidth>650?529:335)+'px')))}addEventListener('resize',fit);fit()`),
  poster: doc('main{width:4096px;height:512px}button{width:100%;height:100%}', '<main><button id="hit">Wide</button></main>', `document.querySelector('button').onclick=()=>parent.postMessage('layout:activate','*')`),
  dynamic: doc('main{width:max-content}input{width:80px;box-sizing:border-box}#block{width:140px;height:22px}', '<main><input id="draft" value="live draft"><div id="block"></div></main>'),
  tall: doc('main{width:180px;height:16000px;display:flex;align-items:end}', '<main><button id="tail">Last action</button></main>', `document.querySelector('button').onclick=()=>parent.postMessage('layout:activate','*')`),
  relativeHeight: doc('main{height:calc(100vh - 3px);width:120px}', '<main><button id="end">Ready</button></main>'),
  wrappable: doc('article{max-width:780px;overflow-wrap:anywhere;line-height:1.35}', `<article>${'宽度随会话变化 LongWordNoBreak '.repeat(50)}</article>`),
  scriptError: doc('button{width:160px;height:60px}', '<button>保留文档</button>', `throw Error('fixture preview error')`),
};

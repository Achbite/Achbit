/*! Feiwan sprite sheets by Achbit Team — CC BY-NC 4.0: https://creativecommons.org/licenses/by-nc/4.0/
 * Project and licensing contact: https://github.com/Achbite/Achbit . Official in-app use, including at work, is allowed.
 * Other commercial reuse requires written permission. JavaScript code: MIT. See LICENSE.md.
 */
const base = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAADAAAABkCAMAAAD3w0NUAAAAHlBMVEUAAACBKjDUcXbpkZT/4b9VGR+uSE5JN0aqjIbq07l5pwGkAAAAAXRSTlMAQObYZgAAAhFJREFUWMPtl4uSwyAIRQG3m/b/f3gjKgKBbczMdvZlZ2zmEDQmuV4C8KKGqp3jVEohbjrCnI4ckGYC4XMOaiCXEPM60tutwtrbGeiYUBdEdOOE2o8FNq4SBt8n3QPICbWvF46D33gg7juv06qbsf/XcTHnHNiBnlsSIl4j+9/EHeQceC08X/1hBzmfd5ADh5cm4XW+JCHmewTQvi/zMYUc5qKOPH3H1/iPb1c0HWj3gqbL12s65GA1fYKHYodkE2ibiVwqHzSxl6bloenBe2AmIA1Nk52B5iaARrvQBEle0433QLvc946Mpt8d77rBNmskUc+xT4QnE7ba+r3FExy2++Ox8REZ7W6Pe8hlJK/djP+edsmn1zRdzmh65jjtSsBy7HoA78cz4DkpP2bpci9u6fk4v/kxM+7H+Z6TmKjzY61EkS779NCP8WMJoJO0qjUO2v2cTz8mMvanNB3ZYq7pmC9oWr03iU9T5tOU+DH9+/S1xiVRrGmlH53witqb4oSYX0nQNfYzzruDqbFVdR/xIn4uB6O6jw2fL09pVxt7wOvDkUfU/bhX2oOP2rsbO8iuMrcqy6WUdg871TSuahpXNZ3V5H9O0y/x6UWJLiWwvQY1dspZHMH3tOdyfvI9feDKXk99T5PU3q6KJ1M6GKwWrv0YEw7WlKdPo+WH2nusfdF2r/k0hN/ZMYf8u/m7+/QH/koPrGXiGxMAAAAASUVORK5CYII=';
const play = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEgAAABQCAMAAACNtsODAAAAFVBMVEUAAACBKjDUcXbpkZT/4b9VGR+uSE4PuqMJAAAAAXRSTlMAQObYZgAAAfJJREFUWMPtmIluwzAIQA1e+/+fPIMvMDjXrC6qgiZ3e9gkdZ031BBuGiDibxxjxBwyc5YHwVPmOl9ZCH9eBGlUCzpunPbF4zmBL87QWDeQeceVQ2xEcU6kQsAZGtMfESrvuHH0OSXEh5Be6f5ggwMGj/MCVNELeTxVCi5PK9JLxwXMOYfHea8Acu38O0j+xvQjeD2SwLcycC7LhczDs8EBLb9WyOH5zQWPhwmnQg7ni7iYCvnT/TL8uS7hT2zHLZ3d3AnX+cTBZMiO584GIWGll5JQVeSCYX6aJhewOvMYq/DoeTXczAdEseDFjMeSyKp1+TBfqNZ3MEXnMHc5NEOOe1R3T2gb2iaZ+epESgerE+ZPn85Xzh44mGMXqsvt/HLpmWrxOL/kbJw6GxbwMHXzaf44+0PxBc7GM84ebLvbZ2e/TPrsI1y0xzjtsw9w7O3xRp99jBc1+33z8f47YL3VoP9PbffZhoN6eqWD4WT/PRztYjzbZzdnG/7GRc7+QJ990tmwxtlPn/3fcUNnOw5mgS3os7PAFnw3UswpeW86XZdP3WxcXt0cfcfnmzRuLlcWvBnSdXlJtPfc+2y1F+Tm3b5cyh8jIqh90npuW2FcXh5ix80cgsOO49sRw8HZ4qasembfmWw5G08p+OmzD/GbxC+JsBH1bbsiEAAAAABJRU5ErkJggg==';
const typing = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEgAAAAUCAMAAAAZf4v5AAAAHlBMVEUAAACBKjDUcXbpkZT/4b9VGR+qjIZJN0bq07l5YXTRmeVjAAAAAXRSTlMAQObYZgAAAOhJREFUOMutk9sSwyAIRFmsNf3/H64QL4j0wbZMJiZnV4JoiP4bMPEb55QSa1jllBN4CozvOckHmKMJZ1y+wPGEMy7CIwuU++hffVi46XTo195xVuG+J1WQJsl5dtXz7r8L7WuuI+5ydbC81bRxWIWTWTN6Itll9u3YePOLUoueXHvQWkGW1wkh735SXdMy1uNFK4fZoMiPUTGDXZ6Fw50A50dfOj4kwkxkS9r8o1W0L2zlWA/l5p8HkIM8hrs/ffM/azSjDqWGHTvvPs+HXwzX61quqpTLQfFFvPmpjDeNmeiQa2V7HPM39CsLCg6/cIwAAAAASUVORK5CYII=';
const baseRows = ['rest', 'alert', 'happy', 'sleep'];
const playRows = ['look', 'scratch', 'travel', 'play'];

export default {
  apply(context) {
    context.register('composer.pet', (container, initial) => {
      const sprite = document.createElement('div');
      Object.assign(sprite.style, { width: '100%', height: '100%', imageRendering: 'pixelated', backgroundRepeat: 'no-repeat' });
      container.append(sprite);
      function update(input) {
        const typingNow = input.pose === 'alert' && !input.activity;
        const waiting = input.activity === 'waiting';
        const playRow = waiting ? -1 : playRows.indexOf(input.pose);
        const sheet = typingNow ? typing : playRow >= 0 ? play : base;
        const cols = sheet === base ? 2 : 3, rows = sheet === base ? 5 : sheet === play ? 4 : 1;
        const row = typingNow ? 0 : waiting ? 4 : playRow >= 0 ? playRow : baseRows.indexOf(input.pose);
        const column = waiting ? input.frame - 1 : input.pose === 'happy' ? 1 - input.frame : input.frame;
        sprite.style.backgroundImage = 'url("' + sheet + '")';
        sprite.style.backgroundSize = cols * 100 + '% ' + rows * 100 + '%';
        sprite.style.backgroundPosition = column * 100 / (cols - 1) + '% ' + (rows === 1 ? 0 : row * 100 / (rows - 1)) + '%';
        sprite.style.transform = input.facing === 'right' ? 'scaleX(-1)' : '';
        sprite.dataset.petPose = input.pose;
      }
      update(initial);
      return { update, dispose() { sprite.remove(); } };
    });
  }
};

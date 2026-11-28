/*! Feiwan sprite sheets by Achbit Team — CC BY-NC 4.0: https://creativecommons.org/licenses/by-nc/4.0/
 * Project and licensing contact: https://github.com/Achbite/Achbit . Official in-app use, including at work, is allowed.
 * Other commercial reuse requires written permission. JavaScript code: MIT. See LICENSE.md.
 */
const base = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAADAAAABQBAMAAACt2OvuAAAAD1BMVEUAAACBKjDUcXbpkZRVGR+NdY/sAAAAAXRSTlMAQObYZgAAAVVJREFUOMvdlWGOhCAMRltOQDmBVE/A7AnM3P9MWwpIGzUz2Ux2k+2v13xG1AcV4CeFJBXPDOlRmHNjWvlgCWZjGVIxQbEBm4BfB0RpY94zkfJz357KWLjed828RsuATG1B4mhZgshaWIPJslyElGU9zJ5BPkCgLA15rhVwGY/uGBCXeMXSLdcMGK/5F+re+fqW8/LKuXyvC7WyDJZ4DlANZudcOamoK+dZF2nNdC7c3uTsfLy6cz5fA5zzlLIJjOcUlqnwvzhvOrWnBx/cgypn+G/cPfeg2EB1qjXH0HS2r21YPO/1bNem8aZ8eNYdM1nP+dBpGaxn73yc7YPT2N/SUF4GB6JpKuH0HDDeObcGnXMX/J3zD5bbMrbsNPD7yk4GNzLsAHjjN4HjD6B3Tlvlfs2cBnLR17jofugT9ENPnvVuqW8G6MPgaMJ0HszGkM7w58/5N+vlVA8Ce+3sAAAAAElFTkSuQmCC';
const play = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAEgAAABQBAMAAABIRi6CAAAAElBMVEUAAACBKjDUcXbpkZRVGR+uSE657yicAAAAAXRSTlMAQObYZgAAAf1JREFUSMfdluFxwyAMRoEJkCYwsruAu4HP+89UJCwQKSTpXdLrlV/PQo4xefmCc68cHvKI99nhSkSpMEzY4We7qOyhqzvcTZOy36OtOyTTpOwp2brDbdJ01jpAbtqOBCB8KiNlPknY78TPXhOt0XJeuWGC8gig6CkWzpCfQVrPTVEuiCdQWVbS6nnCYcrr44m8v8hrzZtU3gJLnScCpDoRMC36fSHConUX/KLb4UJYWlOIlZ33SzTc6qGW+WoZc98UH/MfHO9yfL/l8mFDxyv7tTSNHK+sTaLvNXEe26ks7iP7dOP4cWybstT5czvHCYAZWOVa5ybj9aVyImF1n5dkvYZIKE3Q3C9blr3+sF5fL4exMQ9xXHdWHeebMZkm47j1GkOr946HMc+9Dqb+rx0Ho6xlfJjjN/zAcW2667g25bxujlvfaWs5fh70PceL44McJ5hkujpucxyq7yXHm+P5AkaZLr87k+PucrxmOta6Q5Pj4nhlk+NoHffW8XmON57nuJmY5rgz7F9h4vvGc44bl/FHZxU3c5wPMYVLBg4d50OMZjffQGT+EfSswucTURY5fSPXjxL2NsezQJrdfMPBwY9UjiHishw3lKPc0OW4XNjzSdklk+PVazHQZHfHruR4e9Uhc44vdaLP9C7HW1OX6bMc98/k+Ix/L8e/AOyCgv1WFroEAAAAAElFTkSuQmCC';
const baseRows = ['rest', 'alert', 'happy', 'sleep'];
const playRows = ['look', 'scratch', 'travel', 'play'];

export default {
  apply(context) {
    context.register('composer.pet', (container, initial) => {
      const sprite = document.createElement('div');
      Object.assign(sprite.style, { width: '100%', height: '100%', imageRendering: 'pixelated', backgroundRepeat: 'no-repeat' });
      container.append(sprite);
      function update(input) {
        const row = playRows.indexOf(input.pose);
        const cols = row >= 0 ? 3 : 2;
        const column = input.pose === 'happy' ? 1 - input.frame : input.frame;
        sprite.style.backgroundImage = 'url("' + (row >= 0 ? play : base) + '")';
        sprite.style.backgroundSize = (cols * 100) + '% 400%';
        sprite.style.backgroundPosition = (column * 100 / (cols - 1)) + '% ' + ((row >= 0 ? row : baseRows.indexOf(input.pose)) * 100 / 3) + '%';
        sprite.style.transform = input.facing === 'right' ? 'scaleX(-1)' : '';
        sprite.dataset.petPose = input.pose;
      }
      update(initial);
      return { update, dispose() { sprite.remove(); } };
    });
  }
};

import type { ComposerPetInput } from '../types';
import type { BuiltinPet } from './catalog';
import { atlasCell } from './motion';

const sheets = import.meta.glob<string>('./sprites/*.png', { eager: true, query: '?url', import: 'default' });
export function BuiltinSprite({ id, input }: { id: BuiltinPet; input: Pick<ComposerPetInput, 'pose' | 'activity' | 'frame' | 'facing'> }) {
  const cell = atlasCell(id, input.pose, input.frame, input.activity);
  const url = sheets['./sprites/' + id + (cell.sheet === 'base' ? '' : '-' + cell.sheet) + '.png'];
  return <span className="composer-pet__sprite" style={{
    backgroundImage: 'url("' + url + '")', backgroundSize: cell.cols * 100 + '% ' + cell.rows * 100 + '%',
    backgroundPosition: cell.col * 100 / (cell.cols - 1) + '% ' + (cell.rows === 1 ? 0 : cell.row * 100 / (cell.rows - 1)) + '%',
    transform: input.facing === 'right' ? 'scaleX(-1)' : undefined,
  }} />;
}

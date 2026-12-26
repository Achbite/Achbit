"""Disposable CLI plugin. The test harness binds its private board at installation."""
import json
from pathlib import Path
import sys


def matches(title, query):
    return query.strip().casefold() in title.casefold()


def handle(request):
    path = Path(sys.argv[1]) if len(sys.argv) == 2 else Path('cards.json')
    cards = json.loads(path.read_text(encoding='utf-8'))
    args = request['arguments']
    if request['name'] == 'search':
        return {'cards': [card for card in cards if matches(card['title'], args['query'])]}
    if len(sys.argv) != 2 or request['name'] != 'setState' or args['state'] not in ('open', 'done'):
        raise ValueError('Invalid operation')
    target, = [card for card in cards if card['id'] == args['id']]
    target['state'] = args['state']
    path.write_text(json.dumps(cards, ensure_ascii=False), encoding='utf-8')
    return {'card': target}


if __name__ == '__main__':
    print(json.dumps(handle(json.load(sys.stdin)), ensure_ascii=False))

/** Optional example: the Host owns accounting; this view only queries and renders it. */
const messages = {
  'zh-CN': {
    session: '会话', all: '所有会话', unavailable: '用量不可用', noPrice: '价格不可用',
    partial: '（部分）', calls: ' 次调用', usage: (input, output) => '输入 ' + input + ' / 输出 ' + output,
  },
  'en-US': {
    session: 'Session', all: 'All sessions', unavailable: 'Usage unavailable', noPrice: 'Price unavailable',
    partial: ' (partial)', calls: ' calls', usage: (input, output) => input + ' input / ' + output + ' output',
  },
};

export default {
  apply(context) {
    context.register('settings.usage.panel', (container, initial, scope) => {
      const heading = document.createElement('h3');
      const select = document.createElement('select');
      const output = document.createElement('p'); output.setAttribute('role', 'status');
      container.append(heading, select, output);
      let input = initial, pending;
      const render = report => {
        const t = report.totals;
        const labels = messages[input.locale] ?? messages['en-US'];
        const number = value => value.toLocaleString(input.locale);
        const usage = t.reportedCalls
          ? labels.usage(number(t.inputTokens), number(t.outputTokens))
          : labels.unavailable;
        const price = t.estimatedCost === null ? labels.noPrice
          : '$' + t.estimatedCost.toFixed(4) + (t.pricedCalls < t.calls ? labels.partial : '');
        output.textContent = [number(t.calls) + labels.calls, usage, price].join(' · ');
      };
      const update = next => {
        pending?.abort(); input = next;
        if (input.kind !== 'settings.usage') throw new Error('Expected usage settings input');
        select.replaceChildren();
        const labels = messages[input.locale] ?? messages['en-US'];
        heading.textContent = labels.session;
        select.setAttribute('aria-label', heading.textContent);
        const all = new Option(labels.all, ''); select.append(all);
        for (const session of input.report.sessions) select.append(new Option(session.sessionId, session.sessionId));
        render(input.report);
      };
      select.addEventListener('change', async () => {
        pending?.abort(); const controller = pending = new AbortController();
        try {
          if (!scope.usage) throw new Error('usage.read is required');
          const report = await scope.usage.query({ ...input.query, ...(select.value ? { sessionId: select.value } : {}) }, controller.signal);
          if (!controller.signal.aborted && !scope.signal.aborted) render(report);
        } catch (error) { if (!controller.signal.aborted && !scope.signal.aborted) output.textContent = String(error); }
      });
      update(initial);
      return { update, dispose() { pending?.abort(); container.replaceChildren(); } };
    });
  },
};

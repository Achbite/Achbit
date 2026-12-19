import test from 'node:test';
import assert from 'node:assert/strict';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { findReactElement, loadGuiModules } from './gui-projection-contract.mjs';

test('only the foreground question collapses its history answer controls; historical and answered cards remain intact', async t => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const [{ InteractionCard }, { ComposerQuestionPrompt }] = await loadGuiModules(t, [
    '/src/components/local-agent/InteractionCard.tsx', '/src/components/local-agent/ComposerDecisionPanels.tsx',
  ]);
  const interaction = { interactionId: 'question:one', status: 'pending', kind: 'question',
    prompt: 'Which scope should we inspect?', allowFreeform: true, options: [{ id: 'narrow', label: 'This window' }] };
  const render = (Component, props) => renderToStaticMarkup(createElement(Component, { language: 'en-US', ...props }));
  const foreground = render(ComposerQuestionPrompt, { composer: { pendingInteraction: interaction } });
  assert.match(foreground, /Which scope should we inspect\?/);
  assert.match(foreground, /id="conversation-interaction"/);
  const deferred = render(InteractionCard, { interaction });
  assert.match(deferred, /Which scope should we inspect\?/);
  assert.match(deferred, /This window/);
  assert.equal((deferred.match(/<textarea/g) ?? []).length, 1);
  const compact = render(InteractionCard, { interaction, answerInComposer: true });
  assert.match(compact, /local-agent__question-summary-text/);
  assert.doesNotMatch(compact, /aria-expanded|question-details|question-readonly-options|This window/);
  assert.match(compact, /Answer below/);
  assert.doesNotMatch(compact, /<textarea|<form|class="local-agent__question-choice"/);
  assert.equal((compact.match(/Which scope should we inspect\?/g) ?? []).length, 1,
    'only the short summary remains; details and choices belong to the foreground composer');
  const answered = render(InteractionCard, { interaction: { ...interaction, status: 'answered', response: 'narrow' }, answerInComposer: true });
  assert.match(answered, /This window/);
  assert.doesNotMatch(answered, /<textarea/);
});

test('non-blocking questions stay in history during independent work and return to the composer when the Session awaits answers', async t => {
  const previousStorage = globalThis.sessionStorage;
  globalThis.sessionStorage = { getItem: () => null, setItem() {}, removeItem() {} };
  t.after(() => { if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage; });
  const [{ useLocalAgentStore: store }, { useAgentComposer }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts',
  ]);
  const questions = Array.from({ length: 5 }, (_, index) => ({ interactionId: `question:${index}`, runId: 'run:current',
    kind: 'question', mode: 'continue', status: 'pending', prompt: `Question ${index + 1}`, allowFreeform: true }));
  const interactions = [
    { ...questions[0], interactionId: 'question:previous-run', runId: 'run:previous' },
    { ...questions[0], interactionId: 'question:answered', status: 'answered', response: 'Already answered' },
    { ...questions[0], interactionId: 'question:closed', status: 'closed' },
    ...questions,
  ];
  let composer;
  function Probe() { composer = useAgentComposer('en-US', () => {}); return null; }
  const render = (run, currentInteractions = interactions) => {
    const projection = { sessionId: 'session:questions', interactions: currentInteractions, pendingInteraction: questions[0], plans: [], run };
    const before = structuredClone(projection);
    store.setState({ sessionId: projection.sessionId, projection, loading: false, submitting: false });
    Object.assign(store.getInitialState(), store.getState());
    renderToStaticMarkup(createElement(Probe));
    assert.deepEqual(projection, before, 'presentation does not rewrite pending questions or the run');
    return composer;
  };
  for (const run of [
    { runId: 'run:current', status: 'running' },
    { runId: 'run:current', status: 'waiting', waitingReason: 'approval' },
    { runId: 'run:current', status: 'waiting', waitingReason: 'plan' },
  ]) {
    assert.equal(render(run).pendingInteraction, null);
    assert.equal(composer.interactionNavigation, null);
    assert.equal(composer.textDecision, false, 'non-blocking questions must not take over ordinary input during independent work');
    assert.equal(composer.foregroundInteractionId, null);
    assert.equal(composer.showStopAction, true, 'pending questions cannot remove cancellation while the run is active');
  }
  const waiting = { runId: 'run:current', status: 'waiting', waitingReason: 'userInput' };
  assert.equal(render(waiting).pendingInteraction.interactionId, questions[0].interactionId);
  assert.equal(composer.interactionNavigation.count, 5, 'the total is not capped at the example count of three');
  assert.equal(composer.textDecision, false, 'the question card keeps the ordinary message owner');
  assert.equal(composer.foregroundInteractionId, questions[0].interactionId);
  const updated = interactions.map(item => item.interactionId === questions[0].interactionId ? { ...item, status: 'answered' } : item);
  assert.equal(render(waiting, updated).pendingInteraction.interactionId, questions[1].interactionId);
  assert.equal(composer.interactionNavigation.count, 4);
  assert.equal(render({ runId: 'run:current', status: 'running' }, updated).pendingInteraction, null);
  assert.equal(render(waiting, updated).foregroundInteractionId, questions[1].interactionId, 'remaining questions return on the next user-input wait');
  const immediate = { ...questions[0], interactionId: 'question:blocking', mode: 'wait' };
  for (const request of [immediate, { ...immediate, mode: undefined }, { ...immediate, kind: 'confirmation' }]) {
    assert.equal(render({ runId: 'run:current', status: 'running' }, [...questions, request]).pendingInteraction.interactionId, request.interactionId);
    assert.equal(composer.interactionNavigation.count, 1, 'deferred questions cannot displace an immediate question');
  }
  assert.equal(render(waiting, questions.slice(0, 3)).interactionNavigation.count, 3, 'three groups are not a fixed UI limit');
  for (const status of ['completed', 'failed', 'cancelled', 'indeterminate', 'releasing', 'releaseFailed']) {
    assert.equal(render({ runId: 'run:current', status }, updated).pendingInteraction, null);
    assert.equal(composer.interactionNavigation, null);
  }
  assert.equal(render(waiting, updated.map(item => ({ ...item, status: 'answered' }))).pendingInteraction, null);
});

test('question header shows the dynamic page count and navigation never submits an answer', async t => {
  const [{ ComposerQuestionPrompt }] = await loadGuiModules(t, ['/src/components/local-agent/ComposerDecisionPanels.tsx']);
  const moves = [], answers = [];
  for (const index of [0, 3, 6]) {
    const composer = { pendingInteraction: { interactionId: `question:${index}`, prompt: `Question ${index + 1}` },
      interactionNavigation: { index, count: 7, previous: () => moves.push(index - 1), next: () => moves.push(index + 1) },
      respondInteraction: answer => answers.push(answer) };
    let tree;
    function Probe() { tree = ComposerQuestionPrompt({ language: 'en-US', composer }); return tree; }
    const html = renderToStaticMarkup(createElement(Probe));
    assert.match(html, new RegExp(`${index + 1}/7`));
    const previous = findReactElement(tree, node => node.props['aria-label'] === 'Previous question');
    const next = findReactElement(tree, node => node.props['aria-label'] === 'Next question');
    assert.equal(previous.props.disabled, index === 0);
    assert.equal(next.props.disabled, index === 6);
    if (!previous.props.disabled) previous.props.onClick();
    if (!next.props.disabled) next.props.onClick();
  }
  assert.deepEqual(moves, [1, 2, 4, 5]);
  assert.deepEqual(answers, []);
});

test('a promoted non-blocking question uses the original question and leaves the ordinary draft intact', async t => {
  const previousStorage = globalThis.sessionStorage, previousDocument = globalThis.document;
  const draft = value => JSON.stringify({ draft: value, pastedTexts: [], pastedImages: [], filesystemPaths: [], pluginSelections: [] });
  const ordinaryKey = 'achbit:composer:session:questions';
  const answerKey = `${ordinaryKey}:interaction:question:scope`;
  const saved = new Map([[ordinaryKey, draft('Keep this unrelated follow-up')], [answerKey, draft('Inspect the current window')]]);
  globalThis.sessionStorage = { getItem: key => saved.get(key) ?? null, setItem: (key, value) => saved.set(key, value), removeItem: key => saved.delete(key) };
  t.after(() => {
    if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage;
    if (previousDocument === undefined) delete globalThis.document; else globalThis.document = previousDocument;
  });
  const [{ useLocalAgentStore: store }, { useAgentComposer }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts',
  ]);
  globalThis.document = { activeElement: null };
  const question = { interactionId: 'question:scope', runId: 'run:current', status: 'pending', mode: 'continue',
    kind: 'question', prompt: 'Which window?', allowFreeform: true };
  const projection = { sessionId: 'session:questions', run: { runId: 'run:current', status: 'waiting', waitingReason: 'userInput' },
    interactions: [question], plans: [] };
  const before = structuredClone(projection), answers = [];
  store.setState({ sessionId: projection.sessionId, projection, loading: false, submitting: false, runtimeReady: true,
    respondInteraction: async (...args) => { answers.push(args); },
    sendMessage: () => assert.fail('a question reply is not an ordinary message') });
  Object.assign(store.getInitialState(), store.getState());
  let composer;
  function Probe() { composer = useAgentComposer('en-US', () => {}); return null; }
  renderToStaticMarkup(createElement(Probe));
  assert.equal(composer.draft, 'Keep this unrelated follow-up');
  assert.equal(composer.readInteractionDraft(question.interactionId), 'Inspect the current window');
  assert.equal(composer.canSend, true);
  const submissionUuid = '00000000-0000-4000-8000-000000000086';
  const nextSubmission = t.mock.method(globalThis.crypto, 'randomUUID', () => submissionUuid);
  await composer.respondInteraction(composer.readInteractionDraft(question.interactionId), question.interactionId);
  assert.deepEqual(answers, [['Inspect the current window', 'question:scope', `submission:${submissionUuid}`]]);
  assert.equal(nextSubmission.mock.callCount(), 1, 'the reply carries the identity generated for this draft submission');
  assert.equal(JSON.parse(saved.get(ordinaryKey)).draft, 'Keep this unrelated follow-up');
  assert.equal(JSON.parse(saved.get(answerKey)).draft, '');
  assert.deepEqual(projection, before, 'only the Session response may change question/run facts');
});

test('a reply drafted in history is retained by the existing per-question composer owner when promoted', async t => {
  const previousStorage = globalThis.sessionStorage, previousDocument = globalThis.document;
  const saved = new Map();
  globalThis.sessionStorage = { getItem: key => saved.get(key) ?? null, setItem: (key, value) => saved.set(key, value), removeItem: key => saved.delete(key) };
  t.after(() => {
    if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage;
    if (previousDocument === undefined) delete globalThis.document; else globalThis.document = previousDocument;
  });
  const [{ useLocalAgentStore: store }, { useAgentComposer }, { InteractionCard }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts', '/src/components/local-agent/InteractionCard.tsx',
  ]);
  globalThis.document = { activeElement: null };
  const question = { interactionId: 'question:history-draft', runId: 'run:history-draft', status: 'pending', mode: 'continue',
    kind: 'question', prompt: 'Which component?', allowFreeform: true };
  const projection = { sessionId: 'session:history-draft', run: { runId: question.runId, status: 'running' }, interactions: [question], plans: [] };
  let composer, card;
  function Probe() {
    composer = useAgentComposer('en-US', () => {});
    card = InteractionCard({ interaction: question, language: 'en-US', draft: composer.readInteractionDraft(question.interactionId),
      onDraftChange: composer.updateInteractionDraft });
    return card;
  }
  const render = () => { store.setState({ sessionId: projection.sessionId, projection, loading: false, submitting: false });
    Object.assign(store.getInitialState(), store.getState()); renderToStaticMarkup(createElement(Probe)); };
  render();
  assert.equal(composer.pendingInteraction, null);
  findReactElement(card, node => node.type === 'textarea').props.onChange({ target: { value: 'Show the selector' } });
  assert.equal(composer.readInteractionDraft(question.interactionId), 'Show the selector');
  assert.equal(JSON.parse(saved.get(`achbit:composer:${projection.sessionId}:interaction:${question.interactionId}`)).draft, 'Show the selector');
  projection.run = { ...projection.run, status: 'waiting', waitingReason: 'userInput' };
  render();
  assert.equal(composer.pendingInteraction.interactionId, question.interactionId);
  assert.equal(composer.readInteractionDraft(question.interactionId), 'Show the selector');
  assert.equal(composer.draft, '', 'promotion leaves the message editor untouched');
});

test('shared question choices send stable IDs even when labels match and never invent Markdown choices', async t => {
  const [{ InteractionOptions }] = await loadGuiModules(t, ['/src/components/local-agent/InteractionOptions.tsx']);
  const answers = [];
  const renderOptions = props => {
    let tree;
    function Probe() { tree = InteractionOptions({ interactionId: 'question:choices', surface: 'composer', ...props }); return tree; }
    renderToStaticMarkup(createElement(Probe));
    return tree;
  };
  const choices = renderOptions({ options: [{ id: 'first', label: 'Continue' }, { id: 'second', label: 'Continue' }],
    disabled: false, onAnswer: id => answers.push(id) });
  choices.props.children[1].props.onClick();
  assert.deepEqual(answers, ['second']);
  assert.equal(renderOptions({ options: undefined, disabled: false, onAnswer() {} }), null);
});

test('concurrent approval and text decisions expose separate views without mixing their controls', async t => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const [{ ConversationComposer }] = await loadGuiModules(t, ['/src/components/local-agent/ConversationComposer.tsx']);
  const base = {
    recoveredContent: { filesystemReferences: [], guidanceReferences: [], restoredInputIds: [] },
    profiles: [], selectedProfileId: null, draft: 'Keep the existing configuration', pastedTexts: [], pastedImages: [], failedDrafts: [],
    pendingFilesystemPaths: [], pluginSelections: [], filteredPlugins: [], commandSuggestions: [], textareaRef: { current: null },
    textDecision: false, canSend: true, showStopAction: false, readInteractionDraft: () => '',
    pendingApproval: { approvalId: 'approval:build', preview: { summary: 'Build the Debug application', effects: [], logicalTargets: [] } },
  };
  for (const decision of [
    { pendingInteraction: { interactionId: 'question:scope', kind: 'question', prompt: 'Which test scope?', allowFreeform: true,
      options: [{ id: 'full', label: 'Full pipeline' }] } },
    { pendingPlan: { planId: 'plan:scope', revision: 1, title: 'Prepare the test workspace' } },
  ]) {
    const composer = { ...base, ...decision }, before = structuredClone({ draft: composer.draft, ...decision, pendingApproval: composer.pendingApproval });
    const html = renderToStaticMarkup(createElement(ConversationComposer, { language: 'en-US', composer, uiActionError: null }));
    assert.match(html, /aria-label="Pending decisions"/);
    assert.match(html, /aria-pressed="true"[^>]*>[\s\S]*?Tool permission/);
    assert.match(html, /aria-pressed="false"/);
    assert.match(html, /Build the Debug application/);
    assert.doesNotMatch(html, /Which test scope\?|Full pipeline|Prepare the test workspace/);
    if (decision.pendingPlan) assert.doesNotMatch(html, /<textarea/);
    else {
      assert.match(html, /Build the Debug application[\s\S]*Keep the existing configuration<\/textarea>/);
      assert.equal(html.match(/<textarea/g)?.length, 1);
    }
    assert.deepEqual({ draft: composer.draft, ...decision, pendingApproval: composer.pendingApproval }, before);
    const remaining = renderToStaticMarkup(createElement(ConversationComposer, {
      language: 'en-US', composer: { ...composer, pendingApproval: null }, uiActionError: null,
    }));
    assert.doesNotMatch(remaining, /Build the Debug application|aria-label="Pending decisions"/);
    assert.match(remaining, /Keep the existing configuration<\/textarea>/);
    assert.ok(remaining.includes(decision.pendingPlan?.title ?? decision.pendingInteraction.prompt));
    if (decision.pendingInteraction) {
      assert.match(remaining, /Full pipeline[\s\S]*aria-label="Answer"[\s\S]*Keep the existing configuration<\/textarea>/);
      assert.equal(remaining.match(/<textarea/g)?.length, 2, 'choice, free answer and message remain available together');
    }
  }
});

test('reply text and navigation use the answered question label without rewriting recorded responses', async t => {
  const [{ messageDisplayText }, { conversationNavigation }] = await loadGuiModules(t, [
    '/src/components/local-agent/interactionPresentation.ts', '/src/components/local-agent/conversationWindow.ts',
  ]);
  const questions = [
    { interactionId: 'earlier', options: [{ id: 'same-id', label: 'Wrong question' }] },
    { interactionId: 'current', options: [{ id: 'same-id', label: 'Inspect this window' }] },
  ];
  const message = { role: 'user', content: 'same-id', replyToInteraction: { interactionId: 'current', prompt: 'Choose' }, filesystemReferences: [] };
  assert.equal(messageDisplayText(message, questions), 'Inspect this window');
  assert.equal(messageDisplayText({ ...message, content: 'My own answer' }, questions), 'My own answer');
  const rounds = [{ rows: [{ key: 'reply', item: { type: 'message', value: message } }] }];
  assert.equal(conversationNavigation(rounds, questions)[0].label, 'Inspect this window');
  assert.equal(message.content, 'same-id');
});


test('question replies keep stop available and skip identifies the displayed question', async t => {
  const [{ ConversationComposer }, { ComposerQuestionPrompt, QuestionAnswers }] = await loadGuiModules(t, [
    '/src/components/local-agent/ConversationComposer.tsx', '/src/components/local-agent/ComposerDecisionPanels.tsx',
  ]);
  const answers = [], actions = [];
  const composer = {
    recoveredContent: { filesystemReferences: [], guidanceReferences: [], restoredInputIds: [] },
    profiles: [], selectedProfileId: null, draft: '', readInteractionDraft: () => 'Inspect the current window', pastedTexts: [], pastedImages: [], failedDrafts: [],
    pendingFilesystemPaths: [], pluginSelections: [], filteredPlugins: [], commandSuggestions: [], textareaRef: { current: null },
    textDecision: false, canSend: false, showStopAction: true, submitting: false,
    pendingInteraction: { interactionId: 'question:second', kind: 'question', prompt: 'Which window?', allowFreeform: true },
    respondInteraction: async (...args) => { answers.push(args); },
    cancelRun: async () => { actions.push('stop'); },
    submitDraft: async () => assert.fail('an answer cannot send an ordinary message'),
  };
  let tree, prompt, form;
  function Probe() {
    tree = ConversationComposer({ language: 'en-US', composer, uiActionError: null });
    prompt = ComposerQuestionPrompt({ language: 'en-US', composer, drafts: composer });
    const replies = QuestionAnswers(findReactElement(prompt, node => node.type === QuestionAnswers).props);
    form = findReactElement(replies, node => node.type === 'form');
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  const stop = findReactElement(tree, node => node.type === 'button' && node.props.className?.includes('local-agent__send--stop'));
  const answer = findReactElement(form, node => node.props.type === 'submit');
  const skip = findReactElement(prompt, node => node.props.title === 'Skip');
  assert.equal(answer.props.disabled, false);
  await form.props.onSubmit({ preventDefault() {} });
  assert.deepEqual(answers, [['Inspect the current window', 'question:second']]);
  assert.deepEqual(actions, [], 'submitting an answer does not cancel the run');
  await skip.props.onClick();
  assert.equal(answers[1][1], 'question:second', 'skip must not fall back to the Session default question');
  stop.props.onClick();
  assert.deepEqual(actions, ['stop']);
});

test('a foreground plan accepts revision text while a choice-only question remains pending', async t => {
  const previousStorage = globalThis.sessionStorage, previousDocument = globalThis.document;
  const key = 'achbit:composer:session:plan:plan:plan:current:1';
  const saved = new Map([[key, JSON.stringify({ draft: 'Retain the current configuration', pastedTexts: [], pastedImages: [], filesystemPaths: [], pluginSelections: [] })]]);
  globalThis.sessionStorage = { getItem: key => saved.get(key) ?? null, setItem: (key, value) => saved.set(key, value), removeItem: key => saved.delete(key) };
  t.after(() => {
    if (previousStorage === undefined) delete globalThis.sessionStorage; else globalThis.sessionStorage = previousStorage;
    if (previousDocument === undefined) delete globalThis.document; else globalThis.document = previousDocument;
  });
  const [{ useLocalAgentStore: store }, { useAgentComposer }, { ConversationComposer }] = await loadGuiModules(t, [
    '/src/state/localAgentStore.ts', '/src/components/local-agent/useAgentComposer.ts', '/src/components/local-agent/ConversationComposer.tsx',
  ]);
  globalThis.document = { activeElement: null };
  const question = { interactionId: 'question:choices', runId: 'run:current', status: 'pending', mode: 'continue',
    kind: 'question', prompt: 'Choose a window', allowFreeform: false, options: [{ id: 'current', label: 'Current window' }] };
  const plan = { planId: 'plan:current', runId: 'run:current', revision: 1, title: 'Prepare a report', status: 'pending' };
  const projection = { sessionId: 'session:plan', run: { runId: 'run:current', status: 'waiting', waitingReason: 'plan' },
    interactions: [question], pendingPlan: plan, plans: [plan], contextCompositions: [], queuedInputs: [] };
  const plans = [];
  store.setState({ sessionId: projection.sessionId, projection, loading: false, submitting: false, runtimeReady: true,
    respondPlan: async value => { plans.push(value); },
    respondInteraction: () => assert.fail('revision text must not answer the background question') });
  Object.assign(store.getInitialState(), store.getState());
  let composer, tree;
  function Probe() {
    composer = useAgentComposer('en-US', () => {});
    tree = ConversationComposer({ language: 'en-US', composer, uiActionError: null });
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  assert.equal(composer.draft, 'Retain the current configuration');
  assert.equal(composer.canSend, true);
  const textarea = findReactElement(tree, node => node.type === 'textarea');
  assert.equal(textarea.props.disabled, false, 'a background choice-only question must not disable plan revision input');
  const submit = findReactElement(tree, node => node.type === 'button' && node.props['aria-label'] === 'Request changes');
  assert.equal(submit.props.disabled, false);
  assert.equal(composer.showStopAction, false, 'plan cancellation retains its existing cancel-and-stop control');
  await composer.submitDraft();
  assert.deepEqual(plans, [{ kind: 'requestRevision', text: 'Retain the current configuration' }]);
});

test('only the actually visible composer question is folded when approvals and plans coexist', async t => {
  const [{ composerDecisionView }] = await loadGuiModules(t, ['/src/components/local-agent/composerDecisions.ts']);
  const question = { interactionId: 'question:active' };
  const composer = { conversationKey: 'session:one', pendingApproval: null, pendingPlan: null, pendingInteraction: question };
  assert.equal(composerDecisionView(composer).foregroundInteractionId, question.interactionId);
  const approval = { ...composer, pendingApproval: { approvalId: 'approval:one' } };
  const view = composerDecisionView(approval);
  assert.equal(view.showApproval, true);
  assert.equal(view.foregroundInteractionId, null, 'the history card is the available question entrance while approval is visible');
  assert.equal(composerDecisionView(approval, view.concurrentDecisionKey).foregroundInteractionId, question.interactionId);
  assert.equal(composerDecisionView({ ...approval, conversationKey: 'session:two' }, view.concurrentDecisionKey).foregroundInteractionId, null);
  const plan = { ...approval, pendingPlan: { planId: 'plan:one', revision: 1 } };
  const planView = composerDecisionView(plan);
  assert.equal(composerDecisionView(plan, planView.concurrentDecisionKey).foregroundInteractionId, null,
    'selecting the text decision shows the plan, not the pending question');
  assert.equal(composerDecisionView({ ...composer, pendingInteraction: null }).foregroundInteractionId, null);
});

test('historical non-blocking answers still submit the original option and question, while compact navigation submits nothing', async t => {
  const previousSelf = globalThis.self;
  globalThis.self = {};
  t.after(() => { if (previousSelf === undefined) delete globalThis.self; else globalThis.self = previousSelf; });
  const [{ InteractionCard }] = await loadGuiModules(t, ['/src/components/local-agent/InteractionCard.tsx']);
  const answers = [], focus = [];
  const interaction = { interactionId: 'question:history', kind: 'question', mode: 'continue', status: 'pending',
    prompt: 'Choose a scope', allowFreeform: true, options: [{ id: 'local', label: 'This window' }] };
  const capture = props => {
    let tree;
    function Probe() { tree = InteractionCard({ interaction, language: 'en-US', onRespond: async (...args) => { answers.push(args); }, ...props }); return tree; }
    renderToStaticMarkup(createElement(Probe));
    return tree;
  };
  const compact = capture({ answerInComposer: true, onFocusComposer: () => focus.push('composer') });
  findReactElement(compact, node => node.props.children === 'Answer below').props.onClick();
  assert.deepEqual(focus, ['composer']);
  assert.deepEqual(answers, [], 'focusing the existing answer area is not an answer or a skip');
  const history = capture({});
  findReactElement(history, node => node.props.surface === 'card').props.onAnswer('local');
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(answers, [['local', interaction.interactionId]]);
});

test('a coordinator waiting for human answers retains the ordinary message editor and its draft',async t=>{
  const previous=globalThis.sessionStorage;
  globalThis.sessionStorage={getItem:key=>key==='achbit:composer:S' ? JSON.stringify({draft:'Main draft',filesystemPaths:[],pastedTexts:[],pastedImages:[],pluginSelections:[]}) : null,setItem(){},removeItem(){}};
  t.after(()=>{if(previous===undefined)delete globalThis.sessionStorage;else globalThis.sessionStorage=previous;});
  const [{useAgentComposer},{useLocalAgentStore:store}]=await loadGuiModules(t,['/src/components/local-agent/useAgentComposer.ts','/src/state/localAgentStore.ts']);
  const q={interactionId:'Q',runId:'R',status:'pending',kind:'question',prompt:'Approval scope',allowFreeform:true};
  const projection={sessionId:'S',run:{runId:'R',status:'waiting',waitingReason:'userInput',collaborationRole:'planner'},pendingInteraction:q,
    collaborationRole:'planner',interactions:[q],plans:[],contextCompositions:[],queuedInputs:[]};
  store.setState({sessionId:'S',projection,loading:false,submitting:false});Object.assign(store.getInitialState(),store.getState());
  let composer;function Probe(){composer=useAgentComposer('en-US',()=>{});return null;}
  renderToStaticMarkup(createElement(Probe));
  assert.equal(composer.pendingInteraction,null);assert.equal(composer.textDecision,false);assert.equal(composer.foregroundInteractionId,null);
  assert.equal(composer.draft,'Main draft');assert.equal(projection.pendingInteraction.interactionId,'Q');
});

test('only a rendered matching answered question is replaced by its reply; member history preserves the question and human label',async t=>{
  const [{projectionItems},{MemberConversationRow}]=await loadGuiModules(t,[
    '/src/components/local-agent/conversationItems.ts','/src/components/collaboration/MemberReadingRows.tsx']);
  const q={interactionId:'same',callId:'ask-1',sequence:1,status:'answered',kind:'question',prompt:'看简报还是全文？',
    options:[{id:'short',label:'简报'}],response:'short'};
  const other={...q,interactionId:'other',callId:'ask-2',sequence:2};
  const human={role:'user',messageId:'reply',commandId:'answer',sequence:3,content:'short',replyToInteraction:{interactionId:q.interactionId,prompt:q.prompt}};
  const projection={sessionId:'S',activities:[{activityId:'event-1',kind:'interaction',callId:'ask-1'},{activityId:'event-2',kind:'interaction',callId:'ask-2'}],
    narratives:[],plans:[],interactions:[q,other],messages:[human],timeline:[
      {kind:'toolGroup',sequence:1,timelineId:'questions',activityIds:['event-1','event-2']},
      {kind:'message',sequence:3,messageId:'reply'}]};
  const rows=projectionItems(projection);
  assert.deepEqual(rows.map(item=>item.type==='interaction'?item.value.interactionId:item.type),['other','message']);
  assert.deepEqual(projectionItems({...projection,timeline:projection.timeline.slice(0,1)}).map(item=>item.value.interactionId),['same','other']);
  const html=renderToStaticMarkup(createElement(MemberConversationRow,{row:{kind:'session',item:rows[1]},projection,member:'统筹',language:'zh-CN'}));
  assert.equal(html.match(/看简报还是全文/g)?.length,1);
  assert.match(html,/data-member-message="human"/);
  assert.match(html,/>简报</);
  assert.doesNotMatch(html,/>short</);
});

import test from 'node:test';
import { InMemoryCommandJournal } from './support/memoryJournal.mjs';
import {
  createSession, workspaceBinding, fakeRunPreparation, providerEvent, actorWith, emptyKernel,
  messageCommand, waitForProjection, waitUntil, readEvents, singleEvent, completedExecutionReply,
} from './local-agent-fixtures.mjs';
import assert from 'node:assert/strict';


test('run binding exposes hosted search once and replays its Provider item unchanged', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:hosted-web-search';
  await createSession(journal, sessionId, [workspaceBinding]);
  const hostedItems = [{
    type: 'web_search_call',
    id: 'ws_1',
    status: 'completed',
    action: { type: 'search', queries: ['current compiler release'],
      sources: [{ type: 'url', url: 'https://example.com/compiler-release' }] },
  }, {
    type: 'web_search_call',
    id: 'ws_2',
    status: 'failed',
    action: { type: 'open_page', url: 'https://example.com/unavailable' },
  }, {
    type: 'web_search_call',
    id: 'ws_3',
    status: 'completed',
  }];
  const preparation = fakeRunPreparation({
    apiSurface: 'responses',
    hostedWebSearch: 'web_search',
    webSearch: { owner: 'providerHosted', providerToolType: 'web_search' },
    tools: [{
      name: 'web.search', toolBindingRef: 'tool-binding:search:blocked',
      description: 'Local search adapter.', inputSchema: { type: 'object' },
      possibleEffects: ['network'], availability: 'blocked', origin: 'coreBuiltin',
    }, {
      name: 'web.fetch', toolBindingRef: 'tool-binding:fetch:g1',
      description: 'Read a known URL.', inputSchema: { type: 'object' },
      possibleEffects: ['network'], availability: 'callable', origin: 'coreBuiltin',
    }],
    toolPromptContributions: [{
      contributionRef: 'tool-prompt-contribution:fetch',
      canonicalToolName: 'web.fetch', preparedToolBindingRef: 'tool-binding:fetch:g1',
      origin: 'coreBuiltin', promptSnippet: 'Read a known URL.',
      usageGuidelines: ['Read URLs supplied by the user or earlier results.'],
    }],
  });
  const providerRequests = [];
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      assert.deepEqual(request.hostedTools, [{
        type: 'webSearch',
        providerToolType: 'web_search',
      }]);
      assert.equal(request.tools.some((tool) => tool.name === 'web_search'), false);
      assert.ok(request.tools.some((tool) => tool.name === 'web_fetch'));
      const searchGuidance = request.messages.filter(message => message.role === 'system' && message.content.includes('web_search'));
      assert.equal(searchGuidance.length, 1);
      assert.ok(!searchGuidance[0].content.includes('Read URLs supplied by the user or earlier results.'));
      assert.match(request.tools.find(tool => tool.name === 'web_fetch').description, /Read URLs supplied by the user or earlier results\./u);
      assert.equal(searchGuidance[0].content.match(/\bweb_search\b/gu)?.length, 1);
      if (providerRequests.length === 1) {
        for (const item of hostedItems) {
          yield providerEvent(request.requestId, 'hosted.web-search.completed', {
            item: structuredClone(item),
          });
        }
        yield providerEvent(request.requestId, 'assistant.message', {
          messageId: 'provider-message:hosted-first',
          content: 'First current answer.',
        });
      } else {
        const replay = request.messages.find((message) => (
          message.role === 'assistant'
          && message.content === 'First current answer.'
        ));
        assert.ok(replay, 'prior hosted-search answer must be in the next context');
        assert.deepEqual(replay.providerItems, hostedItems);
        yield providerEvent(request.requestId, 'assistant.message', {
          messageId: 'provider-message:hosted-second',
          content: 'Second answer after exact replay.',
        });
      }
      yield providerEvent(request.requestId, 'completed', {});
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'hosted-web-search',
  );

  await actor.submit(messageCommand(
    sessionId,
    'command:hosted-first',
    'Find the current compiler release.',
  ));
  await waitForProjection(actor, (value) => value.run?.status === 'completed');
  await actor.submit(messageCommand(
    sessionId,
    'command:hosted-second',
    'Use the prior result in this follow-up.',
  ));
  await waitUntil(() => providerRequests.length === 2, 'second hosted Provider request');
  await waitForProjection(actor, (value) => (
    value.run?.status === 'completed'
    && value.messages.some((message) => message.content === 'Second answer after exact replay.')
  ));

  const events = await readEvents(journal, sessionId);
  const settlements = events.filter((event) => event.type === 'provider.turn.settled');
  assert.deepEqual(settlements[0].payload.hostedWebSearchCalls, hostedItems);
  const systemPrefix = (request) => request.messages.slice(
    0, request.messages.findIndex((message) => message.role === 'user'),
  );
  assert.deepEqual(systemPrefix(providerRequests[1]), systemPrefix(providerRequests[0]));
  const firstAssistant = events.find((event) => (
    event.type === 'message.committed'
    && event.payload.content === 'First current answer.'
  ));
  assert.equal(firstAssistant.payload.providerRequestId, settlements[0].payload.providerRequestId);
  const compositions = events.filter((event) => event.type === 'context.composed');
  assert.ok(compositions[0].payload.tools.some((tool) => (
    tool.origin === 'providerHosted'
    && tool.canonicalName === 'web.search'
    && tool.wireName === 'web_search'
  )));
  assert.equal(compositions[0].payload.tools.filter((tool) => tool.canonicalName === 'web.search').length, 1);
  assert.equal(compositions[0].payload.messages.filter((message) => (
    message.contributionId === 'instruction:achbit.tool-guidance'
  )).length, 1);
  assert.ok(compositions[1].payload.messages.some((message) => (
    message.blocks.some((block) => (
      block.kind === 'hostedWebSearch' && block.providerCallId === hostedItems[0].id
    ))
  )));

  await actor.dispose();
});

test('Responses output items preserve narrative, hosted activity, and final-message order', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:ordered-provider-output';
  await createSession(journal, sessionId, [workspaceBinding]);
  const finalText = '发布说明见这里。\uE200cite\uE202turn0search0\uE201';
  const nativeItems = [{
    type: 'message',
    id: 'provider-message:search-intro',
    role: 'assistant',
    phase: 'commentary',
    status: 'completed',
    content: [{ type: 'output_text', text: 'I will search first.' }],
  }, {
    type: 'web_search_call',
    id: 'provider-search:first',
    status: 'completed',
  }, {
    type: 'message',
    id: 'provider-message:search-follow-up',
    role: 'assistant',
    phase: 'commentary',
    status: 'completed',
    content: [{ type: 'output_text', text: 'I found a release page and will inspect it.' }],
  }, {
    type: 'web_search_call',
    id: 'provider-search:second',
    status: 'failed',
    action: { type: 'open_page', url: 'https://example.com/compiler-release' },
  }, {
    type: 'message',
    id: 'provider-message:search-final',
    role: 'assistant',
    phase: 'final_answer',
    status: 'completed',
    content: [{ type: 'output_text', text: finalText, annotations: [{ type: 'url_citation', url: 'https://example.com/compiler-release', title: 'Compiler release', start_index: 8, end_index: finalText.length }] }],
  }];
  const preparation = fakeRunPreparation({ contextWindowTokens: 8192,
    apiSurface: 'responses',
    hostedWebSearch: 'web_search',
    webSearch: { owner: 'providerHosted', providerToolType: 'web_search' },
  });
  const providerRequests = [];
  let completeFinalItem;
  const finalItemHeld = new Promise((resolve) => { completeFinalItem = resolve; });
  let completeFirstTurn;
  const firstTurnHeld = new Promise((resolve) => { completeFirstTurn = resolve; });
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      if (providerRequests.length === 1) {
        for (const [outputIndex, item] of nativeItems.entries()) {
          if (item.type === 'message') {
            yield providerEvent(request.requestId, 'text.delta', {
              text: item.content[0].text,
              outputIndex,
            });
            if (outputIndex === nativeItems.length - 1) await finalItemHeld;
          }
          yield providerEvent(request.requestId, 'output.item.completed', {
            outputIndex,
            item: structuredClone(item),
          });
        }
        await firstTurnHeld;
      } else {
        const replay = request.messages.find((message) => message.providerOutputBlocks);
        assert.ok(replay, 'the next turn must replay the ordered Provider output');
        assert.equal(replay.content, '');
        assert.deepEqual(
          replay.providerOutputBlocks.map((block) => block.kind),
          ['narrative', 'providerHosted', 'narrative', 'providerHosted', 'finalMessage'],
        );
        assert.deepEqual(
          replay.providerOutputBlocks.map((block) => block.item),
          nativeItems,
        );
        yield providerEvent(request.requestId, 'assistant.message', {
          messageId: 'provider-message:ordered-follow-up',
          content: 'The ordered output was replayed.',
        });
      }
      yield providerEvent(request.requestId, 'completed', {});
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    emptyKernel(),
    preparation.port,
    'ordered-provider-output',
  );

  await actor.submit(messageCommand(
    sessionId,
    'command:ordered-first',
    'Search for the current compiler release.',
  ));
  const finalStreamingProjection = await waitForProjection(actor, (value) => (
    value.assistantDraft?.blocks?.at(-1)?.outputIndex === nativeItems.length - 1
    && value.assistantDraft.blocks.at(-1)?.kind === 'message'
  ));
  assert.equal(
    finalStreamingProjection.assistantDraft.blocks.at(-1).content,
    nativeItems.at(-1).content[0].text,
  );
  assert.equal(finalStreamingProjection.assistantDraft.blocks.at(-1).displayContent, '发布说明见这里。');
  completeFinalItem();
  const streamingProjection = await waitForProjection(actor, (value) => (
    value.assistantDraft?.blocks?.length === nativeItems.length
    && value.assistantDraft.blocks.at(-1)?.kind === 'finalMessage'
  ));
  assert.equal(streamingProjection.assistantDraft.content, undefined);
  assert.equal(streamingProjection.assistantDraft.reasoningContent, undefined);
  assert.deepEqual(
    streamingProjection.assistantDraft.blocks.map((block) => block.kind),
    ['narrative', 'providerHosted', 'narrative', 'providerHosted', 'finalMessage'],
  );
  assert.deepEqual(
    streamingProjection.assistantDraft.blocks.map((block) => block.outputIndex),
    [0, 1, 2, 3, 4],
  );
  assert.equal(Object.hasOwn(streamingProjection.assistantDraft.blocks[1], 'action'), false);
  assert.deepEqual(streamingProjection.assistantDraft.blocks[3].action, nativeItems[3].action);
  completeFirstTurn();
  const firstProjection = await waitForProjection(
    actor,
    (value) => value.run?.status === 'completed',
  );
  const firstEvents = await readEvents(journal, sessionId);
  const firstSettlement = singleEvent(firstEvents, 'provider.turn.settled');
  assert.deepEqual(
    firstSettlement.payload.orderedOutputBlocks.map((block) => block.kind),
    ['narrative', 'providerHosted', 'narrative', 'providerHosted', 'finalMessage'],
  );
  assert.deepEqual(
    firstSettlement.payload.orderedOutputBlocks.map((block) => block.item),
    nativeItems,
  );
  assert.equal(firstEvents.some((event) => (
    event.type === 'tool.requested' || event.type === 'tool.completed'
  )), false, 'Provider-hosted activity must not create Kernel tool facts');

  const orderedBlocks = firstSettlement.payload.orderedOutputBlocks;
  const narrativeIds = new Set(orderedBlocks.flatMap((block) => (
    block.kind === 'narrative' ? [block.narrativeId] : []
  )));
  const activityIds = new Set(orderedBlocks.flatMap((block) => (
    block.kind === 'providerHosted' ? [block.activityId] : []
  )));
  const finalMessageId = orderedBlocks.find((block) => block.kind === 'finalMessage').messageId;
  assert.equal(firstProjection.messages.find(message => message.messageId === finalMessageId).content, finalText);
  assert.equal(firstProjection.messages.find(message => message.messageId === finalMessageId).displayContent,
    '发布说明见这里。[Compiler release](<https://example.com/compiler-release>)');
  assert.deepEqual(firstProjection.messages.find(message => message.messageId === finalMessageId).sourceReferences, {
    citations: [{ url: 'https://example.com/compiler-release', title: 'Compiler release' }], unresolved: false,
  });
  const orderedTimelineKinds = firstProjection.timeline.flatMap((item) => {
    if (item.kind === 'narrative' && narrativeIds.has(item.narrativeId)) return ['narrative'];
    if (
      item.kind === 'toolGroup'
      && item.activityIds.some((activityId) => activityIds.has(activityId))
    ) return ['providerHosted'];
    if (item.kind === 'message' && item.messageId === finalMessageId) return ['finalMessage'];
    return [];
  });
  assert.deepEqual(
    orderedTimelineKinds,
    ['narrative', 'providerHosted', 'narrative', 'providerHosted', 'finalMessage'],
  );
  assert.deepEqual(
    firstProjection.timeline.flatMap((item) => (
      item.kind === 'narrative' && narrativeIds.has(item.narrativeId)
        || item.kind === 'message' && item.messageId === finalMessageId
        ? [item.outputIndex]
        : []
    )),
    [0, 2, 4],
  );
  assert.deepEqual(
    firstProjection.timeline.flatMap((item) => (
      item.kind === 'narrative' && narrativeIds.has(item.narrativeId)
        || item.kind === 'message' && item.messageId === finalMessageId
        ? [item.streamId]
        : []
    )),
    streamingProjection.assistantDraft.blocks.flatMap((block) => {
      if (block.kind === 'providerHosted') return [];
      assert.equal(typeof block.streamId, 'string');
      assert.ok(block.streamId.length > 0);
      return [block.streamId];
    }),
  );
  assert.deepEqual(
    [...activityIds].map((activityId) => firstProjection.activities.find((activity) => (
      activity.activityId === activityId
    ))?.kind),
    ['providerHosted', 'providerHosted'],
  );
  const hostedActivities = [...activityIds].map(activityId => firstProjection.activities
    .find(activity => activity.activityId === activityId).providerHosted);
  assert.equal(Object.hasOwn(hostedActivities[0], 'action'), false);
  assert.deepEqual(hostedActivities[1].action, nativeItems[3].action);
  assert.equal(
    firstProjection.messages.find((message) => message.messageId === finalMessageId)?.content,
    finalText,
  );

  await actor.submit(messageCommand(
    sessionId,
    'command:ordered-follow-up',
    'Continue from that result.',
  ));
  await waitUntil(() => providerRequests.length === 2, 'ordered Provider replay request');
  await waitForProjection(actor, (value) => (
    value.run?.status === 'completed'
    && value.messages.some((message) => message.content === 'The ordered output was replayed.')
  ));

  await actor.dispose();
});

test('explicit commentary streams before settlement and continues the same run without changing the prefix', async (t) => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:commentary-continuation';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparation = fakeRunPreparation({ apiSurface: 'responses' });
  const requests = [];
  const intro = { type: 'message', id: 'provider-message:intro', role: 'assistant', phase: 'commentary',
    status: 'completed', content: [{ type: 'output_text', text: 'I will inspect the current implementation.' }] };
  let finishIntro, finishAnswer;
  const introHeld = new Promise((resolve) => { finishIntro = resolve; });
  const answerHeld = new Promise((resolve) => { finishAnswer = resolve; });
  const provider = { async *stream(request) {
    requests.push(structuredClone(request));
    assert.ok(requests.length <= 2);
    if (requests.length === 1) {
      yield providerEvent(request.requestId, 'text.delta', { outputIndex: 0, text: intro.content[0].text });
      await introHeld;
      yield providerEvent(request.requestId, 'output.item.completed', { outputIndex: 0, item: intro });
    } else {
      assert.equal(request.runId, requests[0].runId);
      assert.deepEqual(request.tools, requests[0].tools);
      assert.deepEqual(request.messages.slice(0, requests[0].messages.length), requests[0].messages);
      const replay = request.messages.find((message) => message.providerOutputBlocks);
      assert.deepEqual(replay.providerOutputBlocks.map((block) => block.item), [intro]);
      assert.equal(replay.providerOutputBlocks[0].kind, 'narrative');
      await answerHeld;
      yield providerEvent(request.requestId, 'output.item.completed', { outputIndex: 0, item: {
        ...intro, id: 'provider-message:answer', phase: 'final_answer',
        content: [{ type: 'output_text', text: 'The inspection is complete.' }],
      } });
    }
    yield providerEvent(request.requestId, 'completed', {});
  } };
  const actor = actorWith(journal, sessionId, provider, emptyKernel(), preparation.port, 'commentary');
  t.after(async () => { finishIntro(); finishAnswer(); await actor.dispose(); });
  await actor.submit(messageCommand(sessionId, 'command:commentary', 'Inspect the implementation.'));
  const draft = await waitForProjection(actor, (value) => value.assistantDraft?.blocks[0]?.content === intro.content[0].text);
  assert.equal(draft.run.status, 'running');
  assert.equal(draft.assistantDraft.activity.phase, 'generatingOutput');
  assert.ok(draft.assistantDraft.activity.lastContentAt);
  assert.equal((await readEvents(journal, sessionId)).some((event) => event.type === 'provider.turn.settled'), false);
  finishIntro();
  const continuing = await waitForProjection(actor, (value) => requests.length === 2 || value.run?.status === 'failed');
  assert.equal(continuing.run.status, 'running', JSON.stringify(continuing.terminalError));
  assert.equal(requests.length, 2);
  const events = await readEvents(journal, sessionId);
  assert.equal(singleEvent(events, 'narrative.committed').payload.content, intro.content[0].text);
  assert.equal(events.some((event) => event.type === 'run.finishing'), false);
  assert.equal(events.filter((event) => event.type === 'input.accepted').length, 1);
  finishAnswer();
  const completed = await waitForProjection(actor, (value) => value.run?.status === 'completed');
  assert.equal(completed.messages.at(-1).content, 'The inspection is complete.');
  assert.equal((await readEvents(journal, sessionId)).filter((event) => event.type === 'provider.turn.settled').length, 2);
  assert.equal(preparation.released.length, 1);
});

test('native function_call identity survives settlement, execution, and replay', async () => {
  const journal = new InMemoryCommandJournal();
  const sessionId = 'session:ordered-provider-tool';
  await createSession(journal, sessionId, [workspaceBinding]);
  const preparedTool = {
    toolBindingRef: 'tool-binding:ordered-read:g1',
    name: 'fs.read',
    description: 'Read one fixture path.',
    inputSchema: {
      type: 'object',
      additionalProperties: false,
      required: ['path'],
      properties: { path: { type: 'string' } },
    },
    possibleEffects: ['workspaceRead'],
    availability: 'callable',
    origin: 'coreBuiltin',
  };
  const preparation = fakeRunPreparation({
    apiSurface: 'responses',
    tools: [preparedTool],
  });
  const kernelRequests = [];
  const kernel = emptyKernel({
    async execute(request) {
      kernelRequests.push(structuredClone(request));
      return completedExecutionReply(request, { content: 'ordered fixture contents' });
    },
  });
  const providerRequests = [];
  let nativeItems;
  const provider = {
    async *stream(request) {
      providerRequests.push(structuredClone(request));
      if (providerRequests.length === 1) {
        const definition = request.tools.find((candidate) => (
          candidate.inputSchema?.properties?.path !== undefined
        ));
        assert.ok(definition, 'prepared Kernel tool must be exposed to Responses');
        nativeItems = [{
          type: 'message',
          id: 'provider-message:ordered-read-intro',
          role: 'assistant',
          status: 'completed',
          content: [{ type: 'output_text', text: 'I will read the fixture.' }],
        }, {
          type: 'function_call',
          id: 'provider-item:ordered-read',
          call_id: 'provider-call:ordered-read',
          name: definition.name,
          arguments: JSON.stringify({ workspace: 'primary', path: 'README.md' }),
          status: 'completed',
        }];
        yield providerEvent(request.requestId, 'text.delta', {
          text: 'I will read the fixture.',
          outputIndex: 0,
        });
        for (const [outputIndex, item] of nativeItems.entries()) {
          yield providerEvent(request.requestId, 'output.item.completed', {
            outputIndex,
            item: structuredClone(item),
          });
        }
      } else {
        const replay = request.messages.find((message) => message.providerOutputBlocks);
        assert.ok(replay, 'continuation must replay the native ordered output items');
        assert.deepEqual(replay.providerOutputBlocks.map((block) => block.item), nativeItems);
        const replayedCall = replay.providerOutputBlocks.find((block) => block.kind === 'toolCall');
        assert.ok(replayedCall);
        assert.equal(replayedCall.providerCallId, 'provider-call:ordered-read');
        assert.ok(request.messages.some((message) => (
          message.role === 'tool'
          && message.toolCallId === replayedCall.callId
          && message.providerCallId === replayedCall.providerCallId
        )), 'tool result must retain the exact native provider call identity');
        const finalItem = {
          type: 'message',
          id: 'provider-message:ordered-read-final',
          role: 'assistant',
          status: 'completed',
          content: [{ type: 'output_text', text: 'The ordered read completed.' }],
        };
        yield providerEvent(request.requestId, 'text.delta', {
          text: 'The ordered read completed.',
          outputIndex: 0,
        });
        yield providerEvent(request.requestId, 'output.item.completed', {
          outputIndex: 0,
          item: finalItem,
        });
      }
      yield providerEvent(request.requestId, 'completed', {});
    },
  };
  const actor = actorWith(
    journal,
    sessionId,
    provider,
    kernel,
    preparation.port,
    'ordered-provider-tool',
  );

  await actor.submit(messageCommand(
    sessionId,
    'command:ordered-tool',
    'Read the fixture with the available tool.',
  ));
  const projection = await waitForProjection(actor, (value) => (
    value.run?.status === 'completed'
    && value.messages.some((message) => message.content === 'The ordered read completed.')
  ));
  const events = await readEvents(journal, sessionId);
  const settlements = events.filter((event) => event.type === 'provider.turn.settled');
  const toolRequested = singleEvent(events, 'tool.requested');
  assert.deepEqual(
    settlements[0].payload.orderedOutputBlocks.map((block) => block.kind),
    ['narrative', 'toolCall'],
  );
  const toolBlock = settlements[0].payload.orderedOutputBlocks[1];
  assert.equal(toolBlock.callId, toolRequested.callId);
  assert.equal(toolBlock.providerCallId, toolRequested.payload.providerCallId);
  assert.equal(toolBlock.toolName, toolRequested.payload.toolName);
  assert.equal(toolRequested.payload.providerCallId, 'provider-call:ordered-read');
  assert.equal(kernelRequests.length, 1);
  assert.ok(projection.activities.some((activity) => (
    activity.kind === 'tool' && activity.callId === toolRequested.callId
  )));

  await actor.dispose();
});

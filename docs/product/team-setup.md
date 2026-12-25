# Create a team for the current conversation

Use `projectMembers` for projectId, scopeSessionId, the team, available executors and models. For the CLI steps below, read the installed [operations guide](operations.md) with the built-in file reader. The planner can also read this installed guide instead. Use `achbitCli` and `hostDataDirectory` from **Achbit product resources**. Both paths require a native session with a Shell tool and Host execution enabled. For each Host Shell call supply the reason as the string `requestHostPermission`. No source, private files, general status checks or UI are needed.

Run `"<achbitCli>" --host-data-dir "<hostDataDirectory>" templates list` once to check for an existing template. Reuse an exact match. For a new template, choose an unused ID. With the same executable and Host arguments run `templates save --input -` and pass one JSON object on stdin. Example for two roles:

```json
{"expectedRevision":0,"entity":{"id":"pair","name":"Team","members":[{"id":"first","name":"Analyst","registrationId":"native","roleDescription":"Analyze the request.","contacts":["second"]},{"id":"second","name":"Writer","registrationId":"native","contacts":["first"]}]}}
```

Use the requested names and optional role descriptions. Omitting managerId places the role under the existing center. Local role IDs identify contacts and managers. Set each role's optional `model` to the requested model. The Host resolves unique native model names and validates them. External executors use their own model identifiers. Keep private instructions out of shared templates.

Only if asked to install it here, use the saved revision with `templates apply --input -` and the same Host arguments. Substitute both scope fields from projectMembers and a fresh requestId. Reuse that requestId only for an identical retry.

```json
{"projectId":"PROJECT","scopeSessionId":"SESSION","templateId":"pair","templateRevision":1,"requestId":"UNIQUE","rememberAsDefault":false}
```

Verify the save and apply receipts and refresh projectMembers. The project default stays unchanged. Starting a workflow or dispatch requires a separate request.

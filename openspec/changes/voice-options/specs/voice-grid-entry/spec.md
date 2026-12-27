# Spec Delta

## Purpose

Let PR:BF2 players opt into speaking one English target grid in a Windows desktop proof of concept, then check, correct, and explicitly apply it. This scope covers offline operation after provisioning, not a release commitment or an offline installer.

## ADDED Requirements

### Requirement: AC-1 Optional offline voice entry
The Windows desktop PoC SHALL offer opt-in, on-device English voice entry without changing existing typing or keypad entry.

#### Scenario: Voice has not been enabled
- **WHEN** a player opens the target-grid interface without opting in
- **THEN** the app does not capture microphone audio and existing typing and keypad entry remain available.

#### Scenario: Network is disconnected after provisioning
- **WHEN** an opted-in player uses voice entry with the required local resources present and no network connection
- **THEN** capture, recognition, preview, and confirmation work without a connection or cloud fallback.

### Requirement: AC-2 Bounded focused capture
Voice entry SHALL capture only during an explicit, visibly indicated push-to-talk hold in the focused target-grid interface, up to a finite capture limit.

#### Scenario: Hold and release
- **WHEN** an opted-in player holds push-to-talk in the focused target-grid interface and releases it before the limit
- **THEN** capture starts with a visible indicator, stops on release, and does not restart without a fresh hold.

#### Scenario: Capture is interrupted
- **WHEN** the player cancels, the app or target-grid interface loses focus, voice is disabled, or the capture limit is reached before release
- **THEN** capture stops, the interrupted attempt produces no preview, and returning focus or continuing to hold does not restart it.

#### Scenario: Push-to-talk outside the focused interface
- **WHEN** the player presses push-to-talk while the target-grid interface is not focused
- **THEN** no capture starts.

### Requirement: AC-3 One final utterance per attempt
Voice entry SHALL use only the final recognition result of one completed push-to-talk utterance to offer at most one grid preview per attempt.

#### Scenario: Partial result looks valid
- **WHEN** recognition yields a valid-looking partial result before the attempt finishes
- **THEN** no grid preview is populated and no target changes from that partial result.

#### Scenario: Attempt yields no single complete utterance
- **WHEN** the attempt yields silence, a clipped incomplete phrase, unrelated speech, or multiple grids
- **THEN** no applicable grid preview is offered and the target remains unchanged.

### Requirement: AC-4 Deterministic complete grid grammar
Voice entry SHALL accept a final result only when it maps unambiguously to one complete grid under the English grammar below and passes existing PR:BF2 grid validation.

#### Scenario: Spoken and canonical forms agree
- **WHEN** the final result is `Delta six keypad seven sub three`, `D six keypad 7 sub-keypad 3`, or `D6-7-3`
- **THEN** the preview is `D6-7-3` in every case.

#### Scenario: Explicit components normalize consistently
- **WHEN** a final result uses a grid letter A–M or its NATO word, an explicit row 1–13, and a keypad digit 1–9, optionally followed by a sub-keypad digit 1–9
- **THEN** an otherwise valid spoken form uses `keypad` before the keypad digit and `sub` or `sub-keypad` before the optional final digit; the equivalent written form uses hyphens between row, keypad, and optional sub-keypad components.

#### Scenario: Rows ten through thirteen are explicit
- **WHEN** an otherwise valid grid uses `ten`, `eleven`, `twelve`, or `thirteen` as a whole row number, or their corresponding numerals `10`–`13`
- **THEN** the preview preserves that exact row number without splitting it into keypad digits.

#### Scenario: Keypad delimiter does not repair a malformed row
- **WHEN** the final result is `Delta one two three`, `Delta twelve three`, or `Delta one two keypad three`
- **THEN** no applicable preview is offered; without an explicit keypad boundary the app does not infer the split, and it does not join separately spoken digits into a row. `Delta twelve keypad three` instead previews `D12-3`.

#### Scenario: Incomplete or compact grids are rejected
- **WHEN** the final result is `B3`, `D6-73`, `D6-0`, or another grid that omits the keypad, collapses components into a digit run, or fails existing grid validation
- **THEN** no applicable preview is offered; the app does not guess or repair the grid.

### Requirement: AC-5 Explicit application of the editable preview
Voice entry SHALL create or move a target only once per explicit Apply of a current preview that passes grid validation at confirmation.

#### Scenario: Review and correct before applying
- **WHEN** a recognized grid is shown and the player edits it to another valid grid
- **THEN** neither recognition nor editing changes the target; explicit Apply uses the corrected grid.

#### Scenario: Create or move exactly once
- **WHEN** the player explicitly applies a valid current preview in the intended target context
- **THEN** Apply creates the first target when none exists or moves the intended existing target, and the consumed preview cannot apply again.

#### Scenario: No implicit or spoken confirmation
- **WHEN** the player says `apply`, releases push-to-talk, leaves the preview field, or tries to apply an invalid edit
- **THEN** none of these actions applies a target change; spoken commands are not supported and an invalid edit is identified for correction.

### Requirement: AC-6 Stale attempt and preview invalidation
Voice entry SHALL discard pending results and unconfirmed previews when their attempt or target context is superseded, with no late result restoring discarded state or overwriting a newer edit.

#### Scenario: Map or target context changes
- **WHEN** the player selects or changes the map, selects or changes the target context, goes back, or the original target slot is reused while recognition is pending or a preview is open
- **THEN** the old preview is no longer applicable and delayed results cannot populate a preview or alter a target, even if the player returns to the same map or slot.

#### Scenario: Cancel or retry
- **WHEN** the player cancels the current attempt or starts a retry
- **THEN** the prior pending result and unconfirmed preview are discarded; only a result from the new attempt can populate a fresh preview.

#### Scenario: User edits a grid
- **WHEN** the player changes the target through manual entry or edits the current voice preview
- **THEN** any earlier recognition result is ineligible to replace the edit; manual target changes invalidate the old preview, while preview edits leave only the edited value eligible for explicit Apply.

### Requirement: AC-7 Private and responsive failure handling
Voice entry SHALL keep audio and raw recognition text local and transient while preserving responsive manual controls during recognition and failures.

#### Scenario: Voice data is not retained or sent
- **WHEN** a voice attempt runs, ends, is cancelled, or fails
- **THEN** audio and raw recognition text are not transmitted or saved to persistent storage or diagnostic logs; ordinary handling of the grid the player applies is unchanged.

#### Scenario: Local voice resources fail
- **WHEN** microphone permission is denied, the device is unavailable, or local recognition resources are missing or fail
- **THEN** the app indicates voice is unavailable or failed, leaves the target unchanged, and allows typing and keypad entry without offering remote recognition.

#### Scenario: Recognition is slow
- **WHEN** recognition is still pending after release
- **THEN** the app indicates that voice entry is pending and keeps map navigation, cancellation, and manual grid entry usable without waiting for recognition to finish.

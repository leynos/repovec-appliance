Feature: Recover GitHub authentication when credentials expire

  Scenario: Rotate an expired access token
    Given a stored expired access token and a usable refresh credential
    When the lifecycle operation receives a successful refresh response
    Then the replacement pair is committed before it is returned
    And no device authorization is requested

  Scenario: Reauthorize without refresh capability
    Given a stored expired access token without a refresh credential
    When the lifecycle operation runs interactively
    Then one device authorization prompt is presented before polling
    And approval commits the new credential before success

  Scenario: Recover from an interrupted refresh
    Given the durable credential state records an unfinished refresh
    When the application restarts and the lifecycle operation runs
    Then the old pair is neither returned nor submitted for refresh
    And one new device authorization flow is started

  Scenario: Reject publication after a storage failure
    Given GitHub has returned a replacement token pair
    When committing the replacement fails
    Then the operation returns a storage error without a token
    And no refresh success event is emitted

  Scenario: Ignore a rejection of a superseded credential
    Given one consumer holds generation 7 of the stored credential
    And another operation has since committed generation 8
    When the first consumer reports that generation 7 was rejected
    Then the stored credential remains ready at generation 8
    And a stale rejection event is emitted

  Scenario: Never send a known-expired token for validation
    Given a stored access token whose known deadline has been reached
    When the lifecycle operation runs
    Then no validation request is sent
    And recovery starts with refresh or device authorization

  Scenario: Denial ends the invocation
    Given a stored expired access token without a refresh credential
    When the device authorization is denied
    Then the operation reports the terminal login failure
    And the stored credential remains retired

  Scenario: A transient validation failure releases nothing
    Given a stored unexpired credential with no in-process witness
    When identity validation fails transiently
    Then the operation returns a retryable error
    And the stored credential is unchanged

  Scenario: A rejected credential with refresh rotates instead of prompting
    Given a stored credential that GitHub rejects
    And a usable refresh credential
    When the lifecycle operation runs non-interactively
    Then the stored pair is refreshed
    And no device authorization prompt is presented

  Scenario: A matching rejection retires the ready credential
    Given a stored ready credential at generation 8
    When the consumer reports that generation 8 was rejected
    Then the stored credential is retired
    And the in-process witness is cleared

  Scenario: List repositories without prompting
    Given a stored expired access token without a refresh credential
    When the repository-listing command runs in user-store mode
    Then the operation reports reauthentication required
    And no device authorization request is sent

  Scenario: Diagnostics never reveal a secret
    Given a lifecycle failure whose source carries a sentinel secret
    When the failure is formatted
    Then the source secret does not appear in the text
    And no access token or refresh token appears in the text

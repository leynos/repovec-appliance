Feature: Streamable HTTP endpoint

  Scenario: Answer a modern tool call with JSON
    Given the MCP test server has an accepting fake backend
    When a modern client posts a tool call
    Then the response is one JSON result with status 200

  Scenario: Stream progress before the result
    Given the MCP test server has a fake backend that reports progress
    When a modern client posts a tool call with a progress token
    Then the response is an event stream ending with the result

  Scenario: Describe the server before any other request
    Given the MCP test server has an accepting fake backend
    When a modern client posts server/discover
    Then the response lists the supported versions and the tools capability

  Scenario: Serve a legacy client without a session
    Given the MCP test server has an accepting fake backend
    When a legacy client initializes and then posts a tool call
    Then both responses succeed and neither carries a session header

  Scenario: Refuse the removed stream endpoint
    Given the MCP test server has an accepting fake backend
    When a client sends GET to the MCP endpoint
    Then the response status is 405

  Scenario: Keep the shipped daemon closed
    Given the MCP daemon has no backend or accepted security policies
    When a client posts a tool call
    Then the response status is 503 and no backend is called
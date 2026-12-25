"""Call check_tools on a fresh operator client before and after daemon restart."""


def check_tools(client):
    session = "4f2a9c1e-7b3d-4e58-9a06-1c2d3e4f5a6b"
    cases = [
        dict(tool="list_sessions", arguments={}),
        dict(tool="configure", arguments=dict(change="set", file="settings",
                                              key="schedule.enabled", value=True)),
        dict(tool="start_session", arguments=dict(project="/synthetic", prompt="Go.")),
        dict(tool="read_session", arguments=dict(session=session)),
        dict(tool="message_session", arguments=dict(session=session, text="Hi.")),
        dict(tool="stop_session", arguments=dict(session=session)),
        dict(tool="unknown"),
        dict(tool="list_sessions", role="agent", thread=session,
             arguments=dict(role="agent", thread=session)),
    ]
    for ident, fields in enumerate(cases, 101):
        client.request(ident, "agent_command", **fields)
        error = client.read()
        assert error == dict(type="error", id=ident, code="forbidden",
                             message="a connection with the operator role cannot do this"), error

    # Wire requires a string tool. Arguments default to null.
    for ident, fields in enumerate([{}, dict(tool=42)], 201):
        client.request(ident, "agent_command", **fields)
        error = client.read()
        assert error["type"] == "error" and error["id"] == ident, error
        assert error["code"] == "malformed", error

    client.request(203, "describe_server")
    assert client.result(203)["kind"] == "server"

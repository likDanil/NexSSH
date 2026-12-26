"""Isolated Windows S3 integration test. Requires moto, flask, flask-cors and the release test executable."""
import os
import subprocess
import sys
import threading
from contextlib import contextmanager

import boto3
from moto.moto_server.werkzeug_app import create_backend_app
from werkzeug.serving import make_server


@contextmanager
def fixture():
    server = make_server("127.0.0.1", 0, create_backend_app("s3"), threaded=True)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        endpoint = f"http://127.0.0.1:{server.server_port}"
        client = boto3.client("s3", endpoint_url=endpoint, region_name="us-east-1",
                              aws_access_key_id="fixture-id", aws_secret_access_key="fixture-secret")
        client.create_bucket(Bucket="test-bucket")
        yield client, endpoint, server.server_port
    finally:
        server.shutdown()
        thread.join()
        server.server_close()


if __name__ == "__main__":
    for test in ("buckets::tests::moto_roundtrip", "agents::tools::s3_tools::moto_roundtrip_agent"):
        with fixture() as (_, _, port):
            subprocess.run([sys.argv[1], "--ignored", "--exact", test, "--nocapture"],
                           env=dict(os.environ, NEXSSH_S3_TEST_PORT=str(port)), check=True)

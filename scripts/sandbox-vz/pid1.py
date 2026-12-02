# PID 1 after the root switch, run with python3 -c so the image stays as built: start the agent with the arguments
# core wrote to args.json, reap every orphan the kernel hands to PID 1, and power off once the agent exits.
import ctypes
import json
import os

agent = os.fork()
if agent == 0:
    with open("/mnt/agent/args.json") as args:
        os.execv("/usr/bin/python3", ["/usr/bin/python3", "/mnt/agent/agent.py", *json.load(args)])
while os.wait()[0] != agent:
    pass
os.sync()
ctypes.CDLL(None).reboot(0x4321FEDC)  # LINUX_REBOOT_CMD_POWER_OFF

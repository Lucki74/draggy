# PID 1 after the root switch, run with python3 -c so the image stays as built: start the agent,
# reap every orphan the kernel hands to PID 1, and power off once the agent exits.
import ctypes
import os
import sys

agent = os.fork()
if agent == 0:
    os.execv("/usr/bin/python3", ["/usr/bin/python3", "/mnt/agent/agent.py", sys.argv[1]])
while os.wait()[0] != agent:
    pass
os.sync()
ctypes.CDLL(None).reboot(0x4321FEDC)  # LINUX_REBOOT_CMD_POWER_OFF

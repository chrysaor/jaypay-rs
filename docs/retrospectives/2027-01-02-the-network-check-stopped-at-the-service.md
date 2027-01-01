# The network check stopped at the Service

## What happened

In a copy of the charts, changing only the Kafka container port from 9092 to 9093 passed the network check. The Service still exposed 9092. We found the gap before testing on AWS.

## Cause

The check read the target name `kafka` from the Service and found it in the NetworkPolicy. It never resolved the name on the selected Pods.

## Fix

The chart check now compares each Service port with the declarations on every selected Pod template. It also checks that the Service exposes the port over TCP for calls that the policy must admit. See [Network policy](../../deploy/README.md#network-policy) for the EKS requirements.

## Why the checks missed it

The schemas accepted both port numbers. The existing tests changed callers or policies and left the declarations on the Pods alone.

## What changed so it is caught next time

The chart self-test changes the Kafka container port and requires the error to name the Service and StatefulSet. Unit tests cover names, numbers, protocols and a second workload that also matches the selector.

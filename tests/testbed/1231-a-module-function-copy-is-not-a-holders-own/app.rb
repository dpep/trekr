module Fn
  module_function
  def pick; lookup; end
  def lookup; end
end
Fn.pick

module Fn2
  module_function
  def pick; lookup; end
  def lookup; end
end
class Host
  include Fn2
  def go; pick; end
end
Fn2.pick
Host.new.go

module Fn3
  module_function
  def pick; lookup; end
  def lookup; end
end
class Own
  include Fn3
  def lookup; end
end
Own.new.pick

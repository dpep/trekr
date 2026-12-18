module Helpers
  def helper_macro; end
end

module Body
  extend Helpers
  [1].each { |i| macro_x(i) }
  macro_x(2)
  helper_macro
  def inst; macro_y; end
end

module Concerned
  def self.included(base)
    base.extend(Hooks)
  end
  module Hooks
    def hooked; macro_x(3); end
  end
end

class Holder
  def self.macro_x(i); i; end
  def macro_y; 1; end
  include Body
  include Concerned
end

module Reg
  extend self
  def pick; lookup; end
  def lookup; end
end

module Fn
  module_function
  def pick; lookup; end
  def lookup; end
end

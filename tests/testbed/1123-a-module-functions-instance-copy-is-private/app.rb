module Util
  module_function

  def helper; end
end

class Tool
  include Util

  def go
    helper
    Tool.new.helper
  end
end

Util.helper

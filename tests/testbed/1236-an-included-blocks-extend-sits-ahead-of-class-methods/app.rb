module Named
  def foo; super; end
end

module Validating
  extend ActiveSupport::Concern

  included do
    extend Named
  end

  module ClassMethods
    def foo; end
  end
end

module Api
  extend ActiveSupport::Concern
  include Validating

  included do
    extend Named
  end
end

class Base
  include Api
end

class Direct
  include Validating
end

Base.foo
Direct.foo

module Scoping
  extend ActiveSupport::Concern

  included do
    include Default
  end

  module ClassMethods
    def attrs?
      false
    end
  end
end
